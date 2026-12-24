//! Optional Windows soundboard and Virtual Mic engine.

pub mod hotkey_rules;
pub mod mixer;
#[cfg(any(test, all(target_os = "macos", not(feature = "headless-sim"))))]
pub mod monitor_tap;
pub mod output;
#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
mod output_macos;
pub mod sounds;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::Serialize;

use crate::hotkeys::combos_equal;
use crate::media::audio::SAMPLE_RATE;
use crate::media::denoise::{MicDenoiseConfig, MicDenoiseShared, MicMeterSnapshot};
use crate::settings::{Settings, SoundSlot};

use self::hotkey_rules::{find_conflict, validate_soundboard_hotkey};
use self::mixer::{slot_key, MixCmd};
use self::output::{CableInfo, OutputShared, VirtualMicStatus};
use self::sounds::{
    decode_file, probe_and_validate, Pcm, SoundCache, CACHE_CAP_BYTES, MIN_TRIM_SPAN_MS,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundboardRuntime {
    pub virtual_mic: VirtualMicStatus,
    pub virtual_mic_error: Option<String>,
    pub cable: CableInfo,
    pub playing: usize,
    pub cache_bytes: usize,
}

struct OutputHandle {
    tx: SyncSender<MixCmd>,
    handle: JoinHandle<()>,
    shared: Arc<OutputShared>,
}

impl OutputHandle {
    /// Waits for the thread to close its audio device, which can take seconds. Never call this
    /// while holding `vm` or `monitor`: hotkeys take those locks on the main thread.
    fn stop_and_wait(self) {
        self.shared.stop.store(true, Ordering::Release);
        drop(self.tx);
        let _ = self.handle.join();
    }
}

pub struct SoundboardEngine {
    cache: Mutex<SoundCache>,
    vm: Mutex<Option<OutputHandle>>,
    /// Lets one Virtual Mic change finish before the next starts.
    vm_switch: Mutex<()>,
    monitor: Mutex<Option<OutputHandle>>,
    /// slot key -> (started, expected end) for sounds still playing; drives "press again = stop".
    playing: Mutex<HashMap<u64, (Instant, Instant)>>,
    friends_gain: Arc<AtomicU32>,
    monitor_gain: Arc<AtomicU32>,
    denoise: Arc<MicDenoiseShared>,
}

impl SoundboardEngine {
    pub fn new(denoise_cfg: MicDenoiseConfig) -> Self {
        Self {
            cache: Mutex::new(SoundCache::new(CACHE_CAP_BYTES)),
            vm: Mutex::new(None),
            vm_switch: Mutex::new(()),
            monitor: Mutex::new(None),
            playing: Mutex::new(HashMap::new()),
            friends_gain: Arc::new(AtomicU32::new(800)),
            monitor_gain: Arc::new(AtomicU32::new(800)),
            denoise: Arc::new(MicDenoiseShared::new(denoise_cfg)),
        }
    }

    pub fn set_virtual_mic(&self, on: bool, mic_id: Option<String>) -> Result<(), String> {
        let _switch = self.vm_switch.lock();
        let old = self.vm.lock().take();
        if let Some(old) = old {
            old.stop_and_wait();
        }
        if !on {
            self.denoise.reset_meter();
            return Ok(());
        }

        let (tx, rx) = std::sync::mpsc::sync_channel::<MixCmd>(32);
        let shared = Arc::new(OutputShared::new());
        shared.store_status(VirtualMicStatus::Starting);
        let fg = Arc::clone(&self.friends_gain);
        let dn = Arc::clone(&self.denoise);
        let sh = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("kage-virtual-mic".into())
            .spawn(move || output::run_virtual_mic(mic_id, rx, fg, dn, sh))
            .map_err(|e| format!("Failed to start Virtual Mic thread: {e}"))?;

        *self.vm.lock() = Some(OutputHandle { tx, handle, shared });
        Ok(())
    }

    fn dispatch_monitor(&self, key: u64, pcm: Pcm, gain: f32) {
        let mut mon_guard = self.monitor.lock();
        let mut cmd = MixCmd::Play {
            slot: key,
            pcm,
            gain,
        };
        // Fast path: monitor alive → send under its exit gate (never lost to the idle exit).
        if let Some(mon) = mon_guard.as_ref() {
            match mon.shared.send_if_alive(&mon.tx, cmd) {
                Ok(()) => return,
                Err(back) => cmd = back,
            }
        }
        // Monitor absent or retired: spawn a fresh one. A retired thread plays nothing more and ends
        // by itself. Waiting for it here would freeze the app while its device closes.
        *mon_guard = None;
        {
            let (tx, rx) = std::sync::mpsc::sync_channel::<MixCmd>(32);
            let shared = Arc::new(OutputShared::new());
            shared.store_status(VirtualMicStatus::Starting);
            let mg = Arc::clone(&self.monitor_gain);
            let sh = Arc::clone(&shared);
            match std::thread::Builder::new()
                .name("kage-sb-monitor".into())
                .spawn(move || output::run_monitor(rx, mg, sh))
            {
                Ok(handle) => {
                    *mon_guard = Some(OutputHandle { tx, handle, shared });
                }
                Err(e) => {
                    log::warn!("[kage::soundboard] failed to spawn monitor thread: {e}");
                }
            }
        }
        if let Some(mon) = mon_guard.as_ref() {
            let _ = mon.shared.send_if_alive(&mon.tx, cmd);
        }
    }

    fn dispatch_play(&self, key: u64, pcm: Pcm, gain: f32, monitor_on: bool) {
        {
            let now = Instant::now();
            let len = Duration::from_secs_f64((pcm.len() / 2) as f64 / SAMPLE_RATE as f64);
            let mut playing = self.playing.lock();
            playing.retain(|_, (_, end)| *end > now);
            playing.insert(key, (now, now + len));
        }
        if let Some(vm) = self.vm.lock().as_ref() {
            let _ = vm.tx.try_send(MixCmd::Play {
                slot: key,
                pcm: Arc::clone(&pcm),
                gain,
            });
        }

        if monitor_on {
            self.dispatch_monitor(key, pcm, gain);
        }
    }

    /// Fast-path non-blocking play if `slot` is already in cache.
    /// Returns `true` on cache hit, `false` on miss.
    pub fn play_cached(&self, slot: &SoundSlot, monitor_on: bool) -> bool {
        let Some(pcm) = self.cache.lock().get(&slot.id) else {
            return false;
        };
        let gain = slot.volume.min(100) as f32 * 0.01;
        self.dispatch_play(slot_key(&slot.id), pcm, gain, monitor_on);
        true
    }

    pub fn play(&self, slot: &SoundSlot, monitor_on: bool) -> Result<(), String> {
        // Bind the lookup first: in edition 2021 a guard in an `if let` scrutinee lives through the
        // `else` branch, so `self.cache.lock()` there would self-deadlock and, with it, every later
        // hotkey press on the main thread (the "Not Responding" bug).
        let cached = self.cache.lock().get(&slot.id);
        let pcm = if let Some(cached) = cached {
            cached
        } else {
            // Decode without holding the cache lock: long sounds take a while.
            let decoded = decode_file(Path::new(&slot.file), slot.trim_start_ms, slot.trim_end_ms)?;
            self.cache.lock().insert(&slot.id, Arc::clone(&decoded));
            decoded
        };
        let gain = slot.volume.min(100) as f32 * 0.01;
        self.dispatch_play(slot_key(&slot.id), pcm, gain, monitor_on);
        Ok(())
    }

    /// Plays `[start_ms, end_ms)` of `slot` on the local monitor output only (never
    /// sent to the Virtual Mic), without touching the PCM cache or saved settings.
    pub fn play_preview(&self, slot: &SoundSlot, start_ms: u32, end_ms: u32) -> Result<(), String> {
        if end_ms <= start_ms.saturating_add(MIN_TRIM_SPAN_MS) {
            return Err("Trim selection must be longer than 50 ms.".to_string());
        }
        let pcm = decode_file(Path::new(&slot.file), start_ms, Some(end_ms))?;
        let gain = slot.volume.min(100) as f32 * 0.01;
        self.dispatch_monitor(slot_key("__trim_preview__"), pcm, gain);
        Ok(())
    }

    pub fn invalidate_slot(&self, slot_id: &str) {
        self.cache.lock().remove(slot_id);
    }

    pub fn play_test_chime(&self) {
        let pcm = generate_test_chime_pcm();
        self.dispatch_play(slot_key("__test_chime__"), pcm, 1.0, true);
    }

    pub fn cache_pcm(&self, slot_id: &str, pcm: Pcm) {
        self.cache.lock().insert(slot_id, pcm);
    }

    /// "Press again = stop": if `slot_id` is still playing, stops it on every output and
    /// returns `true`. A re-press within 250 ms of the start (key auto-repeat) is swallowed
    /// (also `true`) so holding the hotkey does not flicker the sound on and off.
    pub fn stop_if_playing(&self, slot_id: &str) -> bool {
        let key = slot_key(slot_id);
        let now = Instant::now();
        {
            let mut playing = self.playing.lock();
            match playing.get(&key) {
                Some((_, end)) if *end > now => {}
                _ => {
                    playing.remove(&key);
                    return false;
                }
            }
            if playing
                .get(&key)
                .is_some_and(|(start, _)| now.duration_since(*start) < Duration::from_millis(250))
            {
                return true;
            }
            playing.remove(&key);
        }
        if let Some(vm) = self.vm.lock().as_ref() {
            let _ = vm.tx.try_send(MixCmd::Stop { slot: key });
        }
        if let Some(mon) = self.monitor.lock().as_ref() {
            let _ = mon.tx.try_send(MixCmd::Stop { slot: key });
        }
        true
    }

    pub fn stop_all(&self) {
        self.playing.lock().clear();
        if let Some(vm) = self.vm.lock().as_ref() {
            let _ = vm.tx.try_send(MixCmd::StopAll);
        }
        let mut mon_guard = self.monitor.lock();
        if let Some(mon) = mon_guard.as_ref() {
            if mon.handle.is_finished() {
                if let Some(finished) = mon_guard.take() {
                    drop(finished.tx);
                    let _ = finished.handle.join();
                }
            } else {
                let _ = mon.tx.try_send(MixCmd::StopAll);
            }
        }
    }

    /// Silences the monitor. Its thread closes the device by itself, so this never blocks.
    pub fn stop_monitor(&self) {
        if let Some(old) = self.monitor.lock().take() {
            old.shared.stop.store(true, Ordering::Release);
        }
    }

    pub fn set_volumes(&self, friends: u32, monitor: u32) {
        self.friends_gain
            .store(friends.min(100) * 10, Ordering::Release);
        self.monitor_gain
            .store(monitor.min(100) * 10, Ordering::Release);
    }

    pub fn set_denoise_config(&self, cfg: MicDenoiseConfig) {
        self.denoise.store_config(cfg);
    }

    pub fn forget_slot(&self, slot_id: &str) {
        self.cache.lock().remove(slot_id);
        let key = slot_key(slot_id);
        if let Some(vm) = self.vm.lock().as_ref() {
            let _ = vm.tx.try_send(MixCmd::Stop { slot: key });
        }
        if let Some(mon) = self.monitor.lock().as_ref() {
            let _ = mon.tx.try_send(MixCmd::Stop { slot: key });
        }
    }

    pub fn release_cache(&self) {
        self.cache.lock().clear();
    }

    pub fn meter_snapshot(&self) -> MicMeterSnapshot {
        self.denoise.snapshot_meter()
    }

    pub fn snapshot(&self) -> SoundboardRuntime {
        {
            let mut mon_guard = self.monitor.lock();
            if mon_guard.as_ref().is_some_and(|m| m.handle.is_finished()) {
                if let Some(finished) = mon_guard.take() {
                    drop(finished.tx);
                    let _ = finished.handle.join();
                }
            }
        }

        let (virtual_mic, virtual_mic_error, vm_playing) = {
            let vm_guard = self.vm.lock();
            match vm_guard.as_ref() {
                Some(h) => (
                    h.shared.load_status(),
                    h.shared.last_error.lock().clone(),
                    h.shared.playing.load(Ordering::Relaxed),
                ),
                None => (VirtualMicStatus::Off, None, 0),
            }
        };

        let mon_playing = self
            .monitor
            .lock()
            .as_ref()
            .map(|h| h.shared.playing.load(Ordering::Relaxed))
            .unwrap_or(0);

        SoundboardRuntime {
            virtual_mic,
            virtual_mic_error,
            cable: output::detect_cable(),
            playing: vm_playing.max(mon_playing),
            cache_bytes: self.cache.lock().bytes(),
        }
    }

    pub fn shutdown(&self) {
        let _ = self.set_virtual_mic(false, None);
        let monitor = self.monitor.lock().take();
        if let Some(monitor) = monitor {
            monitor.stop_and_wait();
        }
        self.cache.lock().clear();
    }
}

impl Drop for SoundboardEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Generates a 440 -> 880 Hz 0.4 s stereo 48 kHz sine chime for setup testing.
pub fn generate_test_chime_pcm() -> Pcm {
    let duration_s = 0.4_f32;
    let frames = (SAMPLE_RATE as f32 * duration_s).round() as usize;
    let mut pcm = Vec::with_capacity(frames * 2);
    let f0 = 440.0_f64;
    let f1 = 880.0_f64;
    let rate = SAMPLE_RATE as f64;
    let dur = duration_s as f64;
    let slope = (f1 - f0) / dur;
    let fade_in = (SAMPLE_RATE / 100) as usize; // 10 ms
    let fade_out = (SAMPLE_RATE * 3 / 100) as usize; // 30 ms

    for i in 0..frames {
        let t = i as f64 / rate;
        let phase = std::f64::consts::TAU * (f0 * t + 0.5 * slope * t * t);
        let env_in = if i < fade_in {
            i as f32 / fade_in.max(1) as f32
        } else {
            1.0
        };
        let env_out = if i + fade_out > frames {
            (frames - i) as f32 / fade_out.max(1) as f32
        } else {
            1.0
        };
        let sample = (phase.sin() as f32) * 0.35 * env_in * env_out;
        pcm.push(sample);
        pcm.push(sample);
    }
    Arc::from(pcm)
}

/// Generates a unique 12-char lowercase hex slot ID.
pub fn generate_slot_id(existing: &[SoundSlot]) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    loop {
        let c = COUNTER.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let pid = std::process::id() as u64;
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for v in [now, c, pid] {
            for b in v.to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        let id = format!("{:012x}", h & 0x0000_ffff_ffff_ffff);
        if !existing.iter().any(|s| s.id == id) {
            return id;
        }
    }
}

/// Checks if a KAGE hotkey (`hotkey_save`, `hotkey_toggle`, `hotkey_record`) collides
/// with Stop-all or any soundboard slot hotkey. Returns the conflicting owner label.
pub fn kage_hotkey_conflicts_with_soundboard(settings: &Settings, accel: &str) -> Option<String> {
    if accel.trim().is_empty() {
        return None;
    }
    if !settings.soundboard_stop_all_hotkey.trim().is_empty()
        && combos_equal(&settings.soundboard_stop_all_hotkey, accel)
    {
        return Some("Stop all sounds".to_string());
    }
    for slot in &settings.soundboard_slots {
        if let Some(hk) = slot.hotkey.as_deref() {
            if !hk.trim().is_empty() && combos_equal(hk, accel) {
                return Some(slot.name.clone());
            }
        }
    }
    None
}

#[derive(Debug, Default)]
pub struct SlotPatch {
    pub name: Option<String>,
    pub hotkey: Option<Option<String>>,
    pub volume: Option<u32>,
    pub trim_start_ms: Option<u32>,
    pub trim_end_ms: Option<Option<u32>>,
}

#[derive(Debug)]
pub struct SlotPatchOutcome {
    pub prev_hotkey: Option<String>,
    pub next_hotkey: Option<String>,
    pub trim_changed: bool,
}

/// Validates and clamps a trim range against an optional file duration.
/// Requires `end > start + 50 ms` whenever a trim is active.
pub fn validate_trim_range(
    start_ms: u32,
    end_ms: Option<u32>,
    duration_ms: Option<u32>,
) -> Result<(u32, Option<u32>), String> {
    if start_ms == 0 && end_ms.is_none() {
        return Ok((0, None));
    }

    let (clamped_start, clamped_end) = match duration_ms {
        Some(dur) => (start_ms.min(dur), end_ms.map(|e| e.min(dur))),
        None => (start_ms, end_ms),
    };

    let effective_end = match (clamped_end, duration_ms) {
        (Some(e), _) => Some(e),
        (None, Some(dur)) => Some(dur),
        (None, None) => None,
    };

    if let Some(eff_end) = effective_end {
        if eff_end <= clamped_start.saturating_add(MIN_TRIM_SPAN_MS) {
            return Err("Trim selection must be longer than 50 ms.".to_string());
        }
    }

    Ok((clamped_start, clamped_end))
}

/// Validates and applies a slot update patch atomically.
pub fn apply_slot_patch(
    settings: &mut Settings,
    id: &str,
    patch: SlotPatch,
) -> Result<SlotPatchOutcome, String> {
    let idx = settings
        .soundboard_slots
        .iter()
        .position(|s| s.id == id)
        .ok_or_else(|| "Sound slot not found.".to_string())?;

    let validated_name = match patch.name {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err("Sound name cannot be empty.".to_string());
            }
            Some(trimmed)
        }
        None => None,
    };

    let validated_hotkey: Option<Option<String>> = match patch.hotkey {
        Some(opt_raw) => {
            let cleaned = opt_raw
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(ref hk) = cleaned {
                validate_soundboard_hotkey(hk)?;
                if let Some(owner) = find_conflict(settings, hk, Some(id)) {
                    return Err(format!("Conflicts with {owner}"));
                }
            }
            Some(cleaned)
        }
        None => None,
    };

    let existing = &settings.soundboard_slots[idx];
    let trim_touched = patch.trim_start_ms.is_some() || patch.trim_end_ms.is_some();
    let mut probed_duration = existing.duration_ms;
    let validated_trim = if trim_touched {
        if probed_duration.is_none() && !existing.file.trim().is_empty() {
            let p = Path::new(&existing.file);
            if p.exists() {
                if let Ok(Some(d)) = probe_and_validate(p) {
                    probed_duration = Some(d);
                }
            }
        }
        let next_start = patch.trim_start_ms.unwrap_or(existing.trim_start_ms);
        let next_end = match patch.trim_end_ms {
            Some(opt) => opt,
            None => existing.trim_end_ms,
        };
        Some(validate_trim_range(next_start, next_end, probed_duration)?)
    } else {
        None
    };

    let slot = &mut settings.soundboard_slots[idx];
    let prev_hk = slot.hotkey.clone();
    let prev_start = slot.trim_start_ms;
    let prev_end = slot.trim_end_ms;
    if let Some(n) = validated_name {
        slot.name = n;
    }
    if let Some(v) = patch.volume {
        slot.volume = v.min(100);
    }
    if let Some(hk) = validated_hotkey {
        slot.hotkey = hk;
    }
    if let Some((s_ms, e_ms)) = validated_trim {
        slot.trim_start_ms = s_ms;
        slot.trim_end_ms = e_ms;
        if slot.duration_ms.is_none() {
            slot.duration_ms = probed_duration;
        }
    }
    let next_hk = slot.hotkey.clone();
    let trim_changed = slot.trim_start_ms != prev_start || slot.trim_end_ms != prev_end;
    Ok(SlotPatchOutcome {
        prev_hotkey: prev_hk,
        next_hotkey: next_hk,
        trim_changed,
    })
}

/// Removes a slot from `settings` and deletes its copied audio file on disk.
pub fn remove_slot(settings: &mut Settings, id: &str) -> Result<SoundSlot, String> {
    let idx = settings
        .soundboard_slots
        .iter()
        .position(|s| s.id == id)
        .ok_or_else(|| "Sound slot not found.".to_string())?;
    let slot = settings.soundboard_slots.remove(idx);
    if !slot.file.trim().is_empty() {
        let _ = std::fs::remove_file(&slot.file);
    }
    Ok(slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::soundboard::hotkey_rules::SHIFT_ONLY_ERROR;

    #[test]
    fn kage_hotkey_conflicts_with_soundboard_finds_slot() {
        let mut s = Settings::default();
        s.soundboard_slots.push(SoundSlot {
            id: "a1b2c3d4e5f6".into(),
            name: "Airhorn".into(),
            file: "airhorn.wav".into(),
            hotkey: Some("Alt+1".into()),
            volume: 100,
            trim_start_ms: 0,
            trim_end_ms: None,
            duration_ms: None,
        });
        assert_eq!(
            kage_hotkey_conflicts_with_soundboard(&s, "Alt+1"),
            Some("Airhorn".to_string())
        );
        assert_eq!(
            kage_hotkey_conflicts_with_soundboard(&s, "Alt+0"),
            Some("Stop all sounds".to_string())
        );
        assert_eq!(kage_hotkey_conflicts_with_soundboard(&s, "Alt+9"), None);
    }

    #[test]
    fn apply_slot_patch_clamps_and_validates() {
        let mut s = Settings::default();
        s.soundboard_slots.push(SoundSlot {
            id: "slot1".into(),
            name: "Horn".into(),
            file: "horn.wav".into(),
            hotkey: Some("Alt+1".into()),
            volume: 80,
            trim_start_ms: 0,
            trim_end_ms: None,
            duration_ms: Some(10_000),
        });

        // Volume > 100 clamps to 100.
        let out = apply_slot_patch(
            &mut s,
            "slot1",
            SlotPatch {
                volume: Some(150),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(s.soundboard_slots[0].volume, 100);
        assert!(!out.trim_changed);

        // Shift-only hotkey rejected with SHIFT_ONLY_ERROR; settings unchanged.
        let before = s.soundboard_slots.clone();
        let err = apply_slot_patch(
            &mut s,
            "slot1",
            SlotPatch {
                hotkey: Some(Some("Shift+1".into())),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err, SHIFT_ONLY_ERROR);
        assert_eq!(s.soundboard_slots, before);

        // Hotkey conflicting with Stop-all rejected with message containing "Stop all sounds".
        let err = apply_slot_patch(
            &mut s,
            "slot1",
            SlotPatch {
                hotkey: Some(Some("Alt+0".into())),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(
            err.contains("Stop all sounds"),
            "expected 'Stop all sounds' in error, got: {err}"
        );
        assert_eq!(s.soundboard_slots, before);

        // Trim range clamps end to duration and marks trim_changed.
        let out = apply_slot_patch(
            &mut s,
            "slot1",
            SlotPatch {
                trim_start_ms: Some(1_000),
                trim_end_ms: Some(Some(25_000)),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(out.trim_changed);
        assert_eq!(s.soundboard_slots[0].trim_start_ms, 1_000);
        assert_eq!(s.soundboard_slots[0].trim_end_ms, Some(10_000));

        // Trim range <= 50 ms rejected; slot unchanged.
        let before_trim = s.soundboard_slots.clone();
        assert!(apply_slot_patch(
            &mut s,
            "slot1",
            SlotPatch {
                trim_start_ms: Some(2_000),
                trim_end_ms: Some(Some(2_050)),
                ..Default::default()
            },
        )
        .is_err());
        assert_eq!(s.soundboard_slots, before_trim);

        // Passing trim_end_ms = Some(None) clears to file end.
        let out = apply_slot_patch(
            &mut s,
            "slot1",
            SlotPatch {
                trim_start_ms: Some(0),
                trim_end_ms: Some(None),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(out.trim_changed);
        assert_eq!(s.soundboard_slots[0].trim_start_ms, 0);
        assert_eq!(s.soundboard_slots[0].trim_end_ms, None);
    }

    #[test]
    fn delete_slot_removes_file_and_entry() {
        let tmp = std::env::temp_dir().join(format!("kage-sb-del-{}.wav", std::process::id()));
        std::fs::write(&tmp, b"dummy").unwrap();
        assert!(tmp.exists());

        let mut s = Settings::default();
        s.soundboard_slots.push(SoundSlot {
            id: "del1".into(),
            name: "Temp".into(),
            file: tmp.to_string_lossy().to_string(),
            hotkey: Some("Alt+2".into()),
            volume: 100,
            trim_start_ms: 0,
            trim_end_ms: None,
            duration_ms: None,
        });

        let removed = remove_slot(&mut s, "del1").unwrap();
        assert_eq!(removed.id, "del1");
        assert!(s.soundboard_slots.is_empty());
        assert!(!tmp.exists(), "expected slot file to be deleted on disk");
    }

    #[test]
    fn play_on_cache_miss_does_not_deadlock() {
        // 0.5 s mono 16-bit WAV at 48 kHz.
        let path = std::env::temp_dir().join(format!("kage-sb-miss-{}.wav", std::process::id()));
        {
            use std::io::Write;
            let frames: u32 = 24_000;
            let data = frames * 2;
            let mut f = std::fs::File::create(&path).unwrap();
            f.write_all(b"RIFF").unwrap();
            f.write_all(&(36 + data).to_le_bytes()).unwrap();
            f.write_all(b"WAVEfmt ").unwrap();
            f.write_all(&16u32.to_le_bytes()).unwrap();
            f.write_all(&1u16.to_le_bytes()).unwrap();
            f.write_all(&1u16.to_le_bytes()).unwrap();
            f.write_all(&48_000u32.to_le_bytes()).unwrap();
            f.write_all(&96_000u32.to_le_bytes()).unwrap();
            f.write_all(&2u16.to_le_bytes()).unwrap();
            f.write_all(&16u16.to_le_bytes()).unwrap();
            f.write_all(b"data").unwrap();
            f.write_all(&data.to_le_bytes()).unwrap();
            for i in 0..frames {
                let s = ((i as f32 * 0.05).sin() * 8000.0) as i16;
                f.write_all(&s.to_le_bytes()).unwrap();
            }
        }
        let slot = SoundSlot {
            id: "miss1".into(),
            name: "Miss".into(),
            file: path.to_string_lossy().to_string(),
            hotkey: Some("Alt+1".into()),
            volume: 100,
            trim_start_ms: 0,
            trim_end_ms: None,
            duration_ms: None,
        };
        let engine = Arc::new(SoundboardEngine::new(MicDenoiseConfig::default()));
        let (tx, rx) = std::sync::mpsc::channel();
        let (e, s) = (Arc::clone(&engine), slot.clone());
        std::thread::spawn(move || {
            let r = e.play(&s, false);
            let hit = e.play_cached(&s, false);
            let _ = tx.send((r, hit));
        });
        let (r, hit) = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("play() on a cache miss deadlocked");
        r.unwrap();
        assert!(hit, "decoded sound should be cached after the first play");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn stop_if_playing_toggles_only_while_sound_is_playing() {
        let engine = SoundboardEngine::new(MicDenoiseConfig::default());
        // Nothing played yet → nothing to stop.
        assert!(!engine.stop_if_playing("slot1"));

        // 1 s sound: an immediate re-press (key auto-repeat) is swallowed, not a stop.
        let pcm: Pcm = vec![0.1_f32; SAMPLE_RATE as usize * 2].into();
        engine.dispatch_play(slot_key("slot1"), pcm, 1.0, false);
        assert!(engine.stop_if_playing("slot1"));
        assert!(engine.playing.lock().contains_key(&slot_key("slot1")));

        // After the debounce window a re-press stops it and clears the entry.
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(engine.stop_if_playing("slot1"));
        assert!(!engine.stop_if_playing("slot1"));

        // A finished sound is not "playing": the next press plays again.
        let short: Pcm = vec![0.1_f32; 96].into(); // 1 ms
        engine.dispatch_play(slot_key("slot2"), short, 1.0, false);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!engine.stop_if_playing("slot2"));

        // Stop all forgets everything.
        let pcm: Pcm = vec![0.1_f32; SAMPLE_RATE as usize * 2].into();
        engine.dispatch_play(slot_key("slot3"), pcm, 1.0, false);
        engine.stop_all();
        assert!(!engine.stop_if_playing("slot3"));
    }

    #[test]
    fn playing_does_not_wait_for_a_retired_monitor_thread() {
        let engine = SoundboardEngine::new(MicDenoiseConfig::default());
        let (tx, _rx) = std::sync::mpsc::sync_channel::<MixCmd>(1);
        let shared = Arc::new(OutputShared::new());
        shared.mark_exited();
        // An audio device that takes long to close.
        let (release, closing) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let _ = closing.recv_timeout(Duration::from_secs(5));
        });
        *engine.monitor.lock() = Some(OutputHandle { tx, handle, shared });

        let started = Instant::now();
        engine.dispatch_monitor(1, vec![0.0_f32; 96].into(), 1.0);
        assert!(started.elapsed() < Duration::from_secs(2), "a hotkey press waited for the old thread");
        let _ = release.send(());
    }

    #[test]
    fn invalidate_slot_evicts_cached_pcm() {
        let engine = SoundboardEngine::new(MicDenoiseConfig::default());
        let pcm: Pcm = vec![0.25_f32; 480].into();
        engine.cache_pcm("slot1", pcm);
        assert!(engine.snapshot().cache_bytes > 0);
        engine.invalidate_slot("slot1");
        assert_eq!(engine.snapshot().cache_bytes, 0);
    }
}

/// Exercises every thread hand-off on real devices; run under the thread sanitizer in CI.
#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]
mod mac_live_tests {
    use super::*;

    #[test]
    #[ignore = "needs loopback audio devices; run through macos-soak.yml"]
    fn mac_engine_live() {
        let mic = std::env::var("KAGE_E2E_MIC").expect("KAGE_E2E_MIC");
        let engine = SoundboardEngine::new(MicDenoiseConfig::default());
        monitor_tap::MONITOR_TAP.set_recording(true);
        for _ in 0..3 {
            engine.set_virtual_mic(true, Some(mic.clone())).unwrap();
            std::thread::sleep(Duration::from_secs(2));
            let state = engine.snapshot();
            assert_eq!(
                state.virtual_mic,
                VirtualMicStatus::Running,
                "{:?}",
                state.virtual_mic_error
            );
            for round in 0..6 {
                engine.play_test_chime();
                engine.set_volumes(50 + round * 10, 100 - round * 10);
                engine.set_denoise_config(MicDenoiseConfig::default());
                let mut tapped = vec![0.0; 960];
                monitor_tap::MONITOR_TAP.mix_into(&mut tapped);
                std::thread::sleep(Duration::from_millis(300));
                if round % 2 == 0 {
                    engine.stop_all();
                }
                let _ = engine.meter_snapshot();
            }
            engine.stop_monitor();
            engine.set_virtual_mic(false, None).unwrap();
        }
        monitor_tap::MONITOR_TAP.set_recording(false);
    }
}
