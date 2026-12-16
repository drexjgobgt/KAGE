//! Optional Windows soundboard and Virtual Mic engine.

pub mod hotkey_rules;
pub mod mixer;
pub mod output;
pub mod sounds;

use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::Serialize;

use crate::hotkeys::combos_equal;
use crate::media::audio::SAMPLE_RATE;
use crate::media::denoise::{MicDenoiseConfig, MicDenoiseShared, MicMeterSnapshot};
use crate::settings::{Settings, SoundSlot};

use self::hotkey_rules::{find_conflict, validate_soundboard_hotkey};
use self::mixer::{slot_key, MixCmd};
use self::output::{CableInfo, OutputShared, VirtualMicStatus};
use self::sounds::{decode_file, Pcm, SoundCache, CACHE_CAP_BYTES};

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

pub struct SoundboardEngine {
    cache: Mutex<SoundCache>,
    vm: Mutex<Option<OutputHandle>>,
    monitor: Mutex<Option<OutputHandle>>,
    friends_gain: Arc<AtomicU32>,
    monitor_gain: Arc<AtomicU32>,
    denoise: Arc<MicDenoiseShared>,
}

impl SoundboardEngine {
    pub fn new(denoise_cfg: MicDenoiseConfig) -> Self {
        Self {
            cache: Mutex::new(SoundCache::new(CACHE_CAP_BYTES)),
            vm: Mutex::new(None),
            monitor: Mutex::new(None),
            friends_gain: Arc::new(AtomicU32::new(800)),
            monitor_gain: Arc::new(AtomicU32::new(800)),
            denoise: Arc::new(MicDenoiseShared::new(denoise_cfg)),
        }
    }

    pub fn set_virtual_mic(&self, on: bool, mic_id: Option<String>) -> Result<(), String> {
        let mut guard = self.vm.lock();
        if let Some(old) = guard.take() {
            old.shared.stop.store(true, Ordering::Release);
            drop(old.tx);
            let _ = old.handle.join();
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

        *guard = Some(OutputHandle { tx, handle, shared });
        Ok(())
    }

    fn dispatch_play(&self, key: u64, pcm: Pcm, gain: f32, monitor_on: bool) {
        if let Some(vm) = self.vm.lock().as_ref() {
            let _ = vm.tx.try_send(MixCmd::Play {
                slot: key,
                pcm: Arc::clone(&pcm),
                gain,
            });
        }

        if monitor_on {
            let mut mon_guard = self.monitor.lock();
            let mut cmd = MixCmd::Play { slot: key, pcm, gain };
            // Fast path: monitor alive → send under its exit gate (never lost to the idle exit).
            if let Some(mon) = mon_guard.as_ref() {
                match mon.shared.send_if_alive(&mon.tx, cmd) {
                    Ok(()) => return,
                    Err(back) => cmd = back,
                }
            }
            // Monitor absent or retired: reap it, then spawn a fresh one below.
            if let Some(finished) = mon_guard.take() {
                drop(finished.tx);
                let _ = finished.handle.join();
            }
            if mon_guard.is_none() {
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
        let pcm = if let Some(cached) = self.cache.lock().get(&slot.id) {
            cached
        } else {
            let decoded = decode_file(Path::new(&slot.file))?;
            self.cache.lock().insert(&slot.id, Arc::clone(&decoded));
            decoded
        };
        let gain = slot.volume.min(100) as f32 * 0.01;
        self.dispatch_play(slot_key(&slot.id), pcm, gain, monitor_on);
        Ok(())
    }

    pub fn play_test_chime(&self) {
        let pcm = generate_test_chime_pcm();
        self.dispatch_play(slot_key("__test_chime__"), pcm, 1.0, true);
    }

    pub fn cache_pcm(&self, slot_id: &str, pcm: Pcm) {
        self.cache.lock().insert(slot_id, pcm);
    }

    pub fn stop_all(&self) {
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

    pub fn stop_monitor(&self) {
        let mut mon_guard = self.monitor.lock();
        if let Some(old) = mon_guard.take() {
            old.shared.stop.store(true, Ordering::Release);
            drop(old.tx);
            let _ = old.handle.join();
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
        if let Some(old) = self.vm.lock().take() {
            old.shared.stop.store(true, Ordering::Release);
            drop(old.tx);
            let _ = old.handle.join();
        }
        if let Some(old) = self.monitor.lock().take() {
            old.shared.stop.store(true, Ordering::Release);
            drop(old.tx);
            let _ = old.handle.join();
        }
        self.cache.lock().clear();
        self.denoise.reset_meter();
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

/// Validates and applies a slot update patch atomically.
/// Returns `(previous_hotkey, next_hotkey)` on success.
pub fn apply_slot_patch(
    settings: &mut Settings,
    id: &str,
    name: Option<String>,
    hotkey: Option<Option<String>>,
    volume: Option<u32>,
) -> Result<(Option<String>, Option<String>), String> {
    let idx = settings
        .soundboard_slots
        .iter()
        .position(|s| s.id == id)
        .ok_or_else(|| "Sound slot not found.".to_string())?;

    let validated_name = match name {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err("Sound name cannot be empty.".to_string());
            }
            Some(trimmed)
        }
        None => None,
    };

    let validated_hotkey: Option<Option<String>> = match hotkey {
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

    let slot = &mut settings.soundboard_slots[idx];
    let prev_hk = slot.hotkey.clone();
    if let Some(n) = validated_name {
        slot.name = n;
    }
    if let Some(v) = volume {
        slot.volume = v.min(100);
    }
    if let Some(hk) = validated_hotkey {
        slot.hotkey = hk;
    }
    let next_hk = slot.hotkey.clone();
    Ok((prev_hk, next_hk))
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
        });

        // Volume > 100 clamps to 100.
        apply_slot_patch(&mut s, "slot1", None, None, Some(150)).unwrap();
        assert_eq!(s.soundboard_slots[0].volume, 100);

        // Shift-only hotkey rejected with SHIFT_ONLY_ERROR; settings unchanged.
        let before = s.soundboard_slots.clone();
        let err =
            apply_slot_patch(&mut s, "slot1", None, Some(Some("Shift+1".into())), None).unwrap_err();
        assert_eq!(err, SHIFT_ONLY_ERROR);
        assert_eq!(s.soundboard_slots, before);

        // Hotkey conflicting with Stop-all rejected with message containing "Stop all sounds".
        let err =
            apply_slot_patch(&mut s, "slot1", None, Some(Some("Alt+0".into())), None).unwrap_err();
        assert!(
            err.contains("Stop all sounds"),
            "expected 'Stop all sounds' in error, got: {err}"
        );
        assert_eq!(s.soundboard_slots, before);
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
        });

        let removed = remove_slot(&mut s, "del1").unwrap();
        assert_eq!(removed.id, "del1");
        assert!(s.soundboard_slots.is_empty());
        assert!(!tmp.exists(), "expected slot file to be deleted on disk");
    }
}
