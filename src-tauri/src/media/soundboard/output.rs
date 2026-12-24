//! Virtual Mic and Monitor audio outputs: WASAPI on Windows, CoreAudio on macOS
//! (`output_macos.rs`), and a silent fake for headless-sim.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::Arc;

use parking_lot::Mutex;
use serde::Serialize;

use super::mixer::{MixCmd, Mixer};
use crate::media::denoise::MicDenoiseShared;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum VirtualMicStatus {
    Off,
    Starting,
    Running,
    NoCable,
    MicMissing,
    CableIsDefaultOutput,
    Error,
}

impl VirtualMicStatus {
    #[inline]
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Starting => 1,
            Self::Running => 2,
            Self::NoCable => 3,
            Self::MicMissing => 4,
            Self::CableIsDefaultOutput => 5,
            Self::Error => 6,
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Starting,
            2 => Self::Running,
            3 => Self::NoCable,
            4 => Self::MicMissing,
            5 => Self::CableIsDefaultOutput,
            6 => Self::Error,
            _ => Self::Off,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CableInfo {
    pub detected: bool,
    pub device_id: Option<String>,
    pub is_default_output: bool,
    /// Microphone name to pick in voice apps, when it is the cable's own device name (macOS).
    pub input_name: Option<String>,
}

pub struct OutputShared {
    pub status: AtomicU8,
    pub last_error: Mutex<Option<String>>,
    pub stop: AtomicBool,
    pub playing: AtomicUsize,
    /// Set (under `exit_gate`) once the thread has committed to exiting.
    pub exited: AtomicBool,
    /// Serialises "engine sends a command" against "idle thread decides to exit",
    /// so a Play sent right at the idle timeout is never lost.
    exit_gate: Mutex<()>,
}

impl Default for OutputShared {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputShared {
    pub fn new() -> Self {
        Self {
            status: AtomicU8::new(VirtualMicStatus::Off.to_u8()),
            last_error: Mutex::new(None),
            stop: AtomicBool::new(false),
            playing: AtomicUsize::new(0),
            exited: AtomicBool::new(false),
            exit_gate: Mutex::new(()),
        }
    }

    /// Engine side: sends `cmd` unless the thread already committed to exit.
    /// Returns the command back when the thread is gone so the caller can respawn.
    pub fn send_if_alive(&self, tx: &SyncSender<MixCmd>, cmd: MixCmd) -> Result<(), MixCmd> {
        let _g = self.exit_gate.lock();
        if self.exited.load(Ordering::Acquire) {
            return Err(cmd);
        }
        let _ = tx.try_send(cmd);
        Ok(())
    }

    /// Thread side: called when idle long enough to exit. Applies any command that
    /// raced in; returns `true` (and marks `exited`) only if none arrived.
    pub fn try_retire(&self, cmds: &Receiver<MixCmd>, mixer: &mut Mixer) -> bool {
        let _g = self.exit_gate.lock();
        let mut got = false;
        while let Ok(cmd) = cmds.try_recv() {
            mixer.apply(cmd);
            got = true;
        }
        if !got {
            self.exited.store(true, Ordering::Release);
        }
        !got
    }

    /// Thread side: marks the thread gone on any exit path.
    pub fn mark_exited(&self) {
        let _g = self.exit_gate.lock();
        self.exited.store(true, Ordering::Release);
    }

    #[inline]
    pub fn load_status(&self) -> VirtualMicStatus {
        VirtualMicStatus::from_u8(self.status.load(Ordering::Acquire))
    }

    #[inline]
    pub fn store_status(&self, s: VirtualMicStatus) {
        self.status.store(s.to_u8(), Ordering::Release);
    }
}

pub fn status_for(cable: &CableInfo, mic_ok: bool) -> VirtualMicStatus {
    if !cable.detected {
        VirtualMicStatus::NoCable
    } else if cable.is_default_output {
        VirtualMicStatus::CableIsDefaultOutput
    } else if !mic_ok {
        VirtualMicStatus::MicMissing
    } else {
        VirtualMicStatus::Starting
    }
}

pub fn detect_cable() -> CableInfo {
    imp::detect_cable()
}

/// Ranks a render endpoint's friendly name as the VB-Cable input (lower is better).
/// Windows often renames "CABLE Input" to e.g. "Speakers (2- VB-Audio Virtual Cable)",
/// so the driver name is accepted too; the 16-channel endpoint is only a last resort.
pub fn cable_rank(friendly_name: &str) -> Option<u8> {
    let n = friendly_name.to_ascii_lowercase();
    let sixteen = n.contains("16ch") || n.contains("16 ch");
    if n.contains("cable input") {
        Some(0)
    } else if n.contains("vb-audio virtual cable") && !sixteen {
        Some(1)
    } else if n.contains("cable in") && sixteen {
        Some(2)
    } else {
        None
    }
}

/// Ranks a macOS device as a virtual cable (lower is better). One device is both ends there.
/// BlackHole 2ch comes first: VB-Cable adds about 100 ms of its own on macOS.
#[cfg(any(test, all(target_os = "macos", not(feature = "headless-sim"))))]
pub fn mac_cable_rank(uid: &str, name: &str) -> Option<u8> {
    let uid = uid.to_ascii_lowercase();
    let name = name.to_ascii_lowercase();
    if name == "blackhole 2ch" {
        Some(0)
    } else if uid.contains("vbaudio.vbcable") || name == "vb-cable" {
        Some(1)
    } else if name.starts_with("blackhole") {
        Some(2)
    } else {
        None
    }
}

/// Thread body. Loops until stop: capture mic -> processor.process_stereo -> + mixer (gain friends) -> render to cable.
/// On device loss: status Error/NoCable/MicMissing, sleep next_backoff_ms, retry.
pub fn run_virtual_mic(
    mic_id: Option<String>,
    cmds: Receiver<MixCmd>,
    friends_gain: Arc<AtomicU32>,
    denoise: Arc<MicDenoiseShared>,
    shared: Arc<OutputShared>,
) {
    imp::run_virtual_mic(mic_id, cmds, friends_gain, denoise, shared);
}

/// Thread body. Renders mixer (gain monitor) to default output; returns 2 s after mixer.is_idle().
pub fn run_monitor(
    cmds: Receiver<MixCmd>,
    monitor_gain: Arc<AtomicU32>,
    shared: Arc<OutputShared>,
) {
    imp::run_monitor(cmds, monitor_gain, Arc::clone(&shared));
    shared.mark_exited();
}

#[cfg(all(windows, not(feature = "headless-sim")))]
mod imp {
    use super::*;
    use std::sync::mpsc::TryRecvError;
    use std::time::{Duration, Instant};

    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, STGM};
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_NORMAL,
    };

    use crate::media::audio::{
        drain_endpoint, open_endpoint, open_render_endpoint_by_id, CoTaskPtr, ComGuard,
        PKEY_DEVICE_FRIENDLY_NAME,
    };
    use crate::media::denoise::MicDenoiseProcessor;
    use crate::media::soundboard::mixer::{next_backoff_ms, Mixer};

    const RENDER_FIFO_CAP: usize = 4800 * 2; // 9600 (100 ms stereo @ 48 kHz)
    const RENDER_FIFO_MAX_LATENCY: usize = 2880 * 2; // 5760 (60 ms stereo @ 48 kHz)
    const MONITOR_IDLE_RELEASE: Duration = Duration::from_secs(2);

    fn sleep_interruptible(total_ms: u64, stop: &AtomicBool) {
        let mut remaining = total_ms;
        while remaining > 0 && !stop.load(Ordering::Acquire) {
            let step = remaining.min(50);
            std::thread::sleep(Duration::from_millis(step));
            remaining -= step;
        }
    }

    pub(super) fn detect_cable() -> CableInfo {
        unsafe {
            let _com = ComGuard::init();
            let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return CableInfo {
                    detected: false,
                    device_id: None,
                    is_default_output: false,
                    input_name: None,
                };
            };

            let default_id = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .ok()
                .and_then(|d| d.GetId().ok())
                .map(|pw| {
                    let _g = CoTaskPtr(pw.0);
                    pw.to_string().unwrap_or_default()
                });

            let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
                return CableInfo {
                    detected: false,
                    device_id: None,
                    is_default_output: false,
                    input_name: None,
                };
            };

            let count = collection.GetCount().unwrap_or(0);
            let mut best: Option<(u8, Option<String>)> = None;
            for i in 0..count {
                let Ok(device) = collection.Item(i) else {
                    continue;
                };
                let name = device
                    .OpenPropertyStore(STGM(0))
                    .ok()
                    .and_then(|store| store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok())
                    .map(|pv| pv.to_string())
                    .unwrap_or_default();
                let Some(rank) = cable_rank(&name) else {
                    continue;
                };
                if best.as_ref().is_some_and(|(r, _)| *r <= rank) {
                    continue;
                }
                let id = device
                    .GetId()
                    .ok()
                    .map(|pw| {
                        let _g = CoTaskPtr(pw.0);
                        pw.to_string().unwrap_or_default()
                    })
                    .filter(|s| !s.is_empty());
                best = Some((rank, id));
            }
            if let Some((_, id)) = best {
                let is_default_output = match (&default_id, &id) {
                    (Some(def), Some(cid)) => def == cid,
                    _ => false,
                };
                return CableInfo {
                    detected: true,
                    device_id: id,
                    is_default_output,
                    input_name: None,
                };
            }
        }

        CableInfo {
            detected: false,
            device_id: None,
            is_default_output: false,
            input_name: None,
        }
    }

    pub(super) fn run_virtual_mic(
        mic_id: Option<String>,
        cmds: Receiver<MixCmd>,
        friends_gain: Arc<AtomicU32>,
        denoise: Arc<MicDenoiseShared>,
        shared: Arc<OutputShared>,
    ) {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);
            let _com = ComGuard::init();

            let mut raw_scratch: Vec<f32> = Vec::with_capacity(4096);
            let mut proc_out: Vec<f32> = Vec::with_capacity(4096);
            let mut render_fifo: Vec<f32> = Vec::with_capacity(RENDER_FIFO_CAP);
            let mut processor = MicDenoiseProcessor::new();
            let mut mixer = Mixer::new();
            let mut dummy_qpc: Option<i64> = None;
            let mut backoff_ms: Option<u64> = None;

            'outer: while !shared.stop.load(Ordering::Acquire) {
                loop {
                    match cmds.try_recv() {
                        Ok(cmd) => mixer.apply(cmd),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => break 'outer,
                    }
                }

                let cable = detect_cable();
                if !cable.detected || cable.is_default_output {
                    let st = status_for(&cable, true);
                    shared.store_status(st);
                    *shared.last_error.lock() = if st == VirtualMicStatus::CableIsDefaultOutput {
                        Some(
                            "CABLE Input is set as your Windows speakers. Switch Windows output back to your headphones."
                                .to_string(),
                        )
                    } else {
                        None
                    };
                    shared.playing.store(0, Ordering::Relaxed);
                    denoise.reset_meter();
                    let wait = next_backoff_ms(backoff_ms);
                    backoff_ms = Some(wait);
                    sleep_interruptible(wait, &shared.stop);
                    continue;
                }

                let mut mic_ep = match open_endpoint(false, mic_id.as_deref()) {
                    Ok(ep) => ep,
                    Err(e) => {
                        shared.store_status(status_for(&cable, false));
                        *shared.last_error.lock() = Some(format!("Microphone unavailable: {e}"));
                        shared.playing.store(0, Ordering::Relaxed);
                        denoise.reset_meter();
                        let wait = next_backoff_ms(backoff_ms);
                        backoff_ms = Some(wait);
                        sleep_interruptible(wait, &shared.stop);
                        continue;
                    }
                };

                shared.store_status(status_for(&cable, true));
                let render_ep = match open_render_endpoint_by_id(cable.device_id.as_deref()) {
                    Ok(ep) => ep,
                    Err(e) => {
                        let _ = mic_ep.client.Stop();
                        shared.store_status(VirtualMicStatus::Error);
                        *shared.last_error.lock() =
                            Some(format!("VB-Cable output unavailable: {e}"));
                        shared.playing.store(0, Ordering::Relaxed);
                        denoise.reset_meter();
                        let wait = next_backoff_ms(backoff_ms);
                        backoff_ms = Some(wait);
                        sleep_interruptible(wait, &shared.stop);
                        continue;
                    }
                };

                backoff_ms = None;
                render_fifo.clear();
                *shared.last_error.lock() = None;
                shared.store_status(VirtualMicStatus::Running);

                let mut lost_reason: Option<(VirtualMicStatus, String)> = None;

                while !shared.stop.load(Ordering::Acquire) {
                    loop {
                        match cmds.try_recv() {
                            Ok(cmd) => mixer.apply(cmd),
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => {
                                let _ = mic_ep.client.Stop();
                                let _ = render_ep.client.Stop();
                                processor.reset(&denoise);
                                break 'outer;
                            }
                        }
                    }

                    raw_scratch.clear();
                    if !drain_endpoint(&mut mic_ep, &mut raw_scratch, &mut dummy_qpc) {
                        lost_reason = Some((
                            VirtualMicStatus::MicMissing,
                            "Microphone disconnected".to_string(),
                        ));
                        break;
                    }

                    if !raw_scratch.is_empty() {
                        proc_out.clear();
                        processor.process_stereo(&raw_scratch, &denoise, &mut proc_out);
                        if !proc_out.is_empty() {
                            let fg = friends_gain.load(Ordering::Acquire) as f32 * 0.001;
                            mixer.mix_into(&mut proc_out, fg);

                            let incoming = if proc_out.len() > RENDER_FIFO_MAX_LATENCY {
                                let skip = (proc_out.len() - RENDER_FIFO_MAX_LATENCY) & !1;
                                &proc_out[skip..]
                            } else {
                                &proc_out[..]
                            };
                            let total = render_fifo.len() + incoming.len();
                            if total > RENDER_FIFO_MAX_LATENCY {
                                let drop_n = (total - RENDER_FIFO_MAX_LATENCY + 1) & !1;
                                let drop_clamped = drop_n.min(render_fifo.len());
                                let keep = render_fifo.len() - drop_clamped;
                                if keep > 0 {
                                    render_fifo.copy_within(drop_clamped.., 0);
                                }
                                render_fifo.truncate(keep);
                            }
                            render_fifo.extend_from_slice(incoming);
                        }
                    }

                    shared
                        .playing
                        .store(mixer.active_voices(), Ordering::Relaxed);

                    if !render_fifo.is_empty() {
                        match render_ep.client.GetCurrentPadding() {
                            Ok(padding) => {
                                let avail_frames =
                                    render_ep.buffer_frames.saturating_sub(padding) as usize;
                                let queued_frames = render_fifo.len() / 2;
                                let frames_to_write = avail_frames.min(queued_frames);
                                if frames_to_write > 0 {
                                    match render_ep.render.GetBuffer(frames_to_write as u32) {
                                        Ok(ptr) => {
                                            let samples = frames_to_write * 2;
                                            if !ptr.is_null() {
                                                std::ptr::copy_nonoverlapping(
                                                    render_fifo.as_ptr() as *const u8,
                                                    ptr,
                                                    samples * std::mem::size_of::<f32>(),
                                                );
                                            }
                                            let _ = render_ep
                                                .render
                                                .ReleaseBuffer(frames_to_write as u32, 0);
                                            let leftover = render_fifo.len() - samples;
                                            if leftover > 0 {
                                                render_fifo.copy_within(samples.., 0);
                                            }
                                            render_fifo.truncate(leftover);
                                        }
                                        Err(e) => {
                                            lost_reason = Some((
                                                VirtualMicStatus::Error,
                                                format!("VB-Cable output error: {e}"),
                                            ));
                                            break;
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                lost_reason = Some((
                                    VirtualMicStatus::Error,
                                    format!("VB-Cable output lost: {e}"),
                                ));
                                break;
                            }
                        }
                    }

                    std::thread::sleep(Duration::from_millis(5));
                }

                let _ = mic_ep.client.Stop();
                let _ = render_ep.client.Stop();
                processor.reset(&denoise);
                shared.playing.store(0, Ordering::Relaxed);

                if shared.stop.load(Ordering::Acquire) {
                    break;
                }

                if let Some((st, msg)) = lost_reason {
                    shared.store_status(st);
                    *shared.last_error.lock() = Some(msg);
                }
                let wait = next_backoff_ms(backoff_ms);
                backoff_ms = Some(wait);
                sleep_interruptible(wait, &shared.stop);
            }

            shared.playing.store(0, Ordering::Relaxed);
            shared.store_status(VirtualMicStatus::Off);
            denoise.reset_meter();
        }
    }

    pub(super) fn run_monitor(
        cmds: Receiver<MixCmd>,
        monitor_gain: Arc<AtomicU32>,
        shared: Arc<OutputShared>,
    ) {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);
            let _com = ComGuard::init();

            let mut render_ep = match open_render_endpoint_by_id(None) {
                Ok(ep) => ep,
                Err(e) => {
                    *shared.last_error.lock() =
                        Some(format!("Speaker/headphone output unavailable: {e}"));
                    shared.store_status(VirtualMicStatus::Error);
                    return;
                }
            };

            *shared.last_error.lock() = None;
            shared.store_status(VirtualMicStatus::Running);

            let mut block: Vec<f32> = Vec::with_capacity(RENDER_FIFO_CAP);
            let max_chunk_frames = block.capacity() / 2;
            let mut mixer = Mixer::new();
            let mut idle_since: Option<Instant> = None;

            while !shared.stop.load(Ordering::Acquire) {
                let mut disconnected = false;
                loop {
                    match cmds.try_recv() {
                        Ok(cmd) => mixer.apply(cmd),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }

                let active = mixer.active_voices();
                shared.playing.store(active, Ordering::Relaxed);

                if active == 0 {
                    if disconnected {
                        break;
                    }
                    let since = *idle_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= MONITOR_IDLE_RELEASE {
                        if shared.try_retire(&cmds, &mut mixer) {
                            break;
                        }
                        idle_since = None;
                        continue;
                    }
                } else {
                    idle_since = None;
                }

                match render_ep.client.GetCurrentPadding() {
                    Ok(padding) => {
                        let avail_frames = render_ep
                            .buffer_frames
                            .saturating_sub(padding)
                            .min(max_chunk_frames as u32)
                            as usize;
                        if avail_frames > 0 {
                            match render_ep.render.GetBuffer(avail_frames as u32) {
                                Ok(ptr) => {
                                    if active == 0 {
                                        let _ = render_ep.render.ReleaseBuffer(
                                            avail_frames as u32,
                                            AUDCLNT_BUFFERFLAGS_SILENT.0 as u32,
                                        );
                                    } else {
                                        let samples = avail_frames * 2;
                                        block.clear();
                                        block.resize(samples, 0.0);
                                        let mg =
                                            monitor_gain.load(Ordering::Acquire) as f32 * 0.001;
                                        mixer.mix_into(&mut block, mg);
                                        if !ptr.is_null() {
                                            std::ptr::copy_nonoverlapping(
                                                block.as_ptr() as *const u8,
                                                ptr,
                                                samples * std::mem::size_of::<f32>(),
                                            );
                                        }
                                        let _ = render_ep
                                            .render
                                            .ReleaseBuffer(avail_frames as u32, 0);
                                    }
                                }
                                Err(_) => {
                                    let _ = render_ep.client.Stop();
                                    match open_render_endpoint_by_id(None) {
                                        Ok(ep) => render_ep = ep,
                                        Err(_) => break,
                                    }
                                }
                            }
                        }
                    }
                    Err(_) => {
                        let _ = render_ep.client.Stop();
                        match open_render_endpoint_by_id(None) {
                            Ok(ep) => render_ep = ep,
                            Err(_) => break,
                        }
                    }
                }

                std::thread::sleep(Duration::from_millis(5));
            }

            let _ = render_ep.client.Stop();
            shared.playing.store(0, Ordering::Relaxed);
            shared.store_status(VirtualMicStatus::Off);
        }
    }
}

#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
use super::output_macos as imp;

#[cfg(not(all(any(windows, target_os = "macos"), not(feature = "headless-sim"))))]
mod imp {
    use super::*;
    use std::sync::mpsc::TryRecvError;
    use std::time::{Duration, Instant};

    use crate::media::soundboard::mixer::Mixer;

    const MONITOR_IDLE_RELEASE: Duration = Duration::from_secs(2);

    pub(super) fn detect_cable() -> CableInfo {
        CableInfo {
            detected: true,
            device_id: Some("sim-cable-input".into()),
            is_default_output: false,
            input_name: None,
        }
    }

    pub(super) fn run_virtual_mic(
        _mic_id: Option<String>,
        cmds: Receiver<MixCmd>,
        friends_gain: Arc<AtomicU32>,
        denoise: Arc<MicDenoiseShared>,
        shared: Arc<OutputShared>,
    ) {
        *shared.last_error.lock() = None;
        shared.store_status(VirtualMicStatus::Running);
        let mut mixer = Mixer::new();
        let mut scratch = [0.0_f32; 960]; // 10 ms stereo @ 48 kHz

        while !shared.stop.load(Ordering::Acquire) {
            loop {
                match cmds.try_recv() {
                    Ok(cmd) => mixer.apply(cmd),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        shared.playing.store(0, Ordering::Relaxed);
                        shared.store_status(VirtualMicStatus::Off);
                        denoise.reset_meter();
                        return;
                    }
                }
            }
            scratch.fill(0.0);
            let fg = friends_gain.load(Ordering::Acquire) as f32 * 0.001;
            mixer.mix_into(&mut scratch, fg);
            shared
                .playing
                .store(mixer.active_voices(), Ordering::Relaxed);
            let cfg = denoise.load_config();
            denoise.update_meter(true, cfg.any_processing_active(), -42.0, -45.0, 0.05, false);
            std::thread::sleep(Duration::from_millis(10));
        }

        shared.playing.store(0, Ordering::Relaxed);
        shared.store_status(VirtualMicStatus::Off);
        denoise.reset_meter();
    }

    pub(super) fn run_monitor(
        cmds: Receiver<MixCmd>,
        monitor_gain: Arc<AtomicU32>,
        shared: Arc<OutputShared>,
    ) {
        *shared.last_error.lock() = None;
        shared.store_status(VirtualMicStatus::Running);
        let mut mixer = Mixer::new();
        let mut scratch = [0.0_f32; 960];
        let mut idle_since: Option<Instant> = None;

        while !shared.stop.load(Ordering::Acquire) {
            let mut disconnected = false;
            loop {
                match cmds.try_recv() {
                    Ok(cmd) => mixer.apply(cmd),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }

            scratch.fill(0.0);
            let mg = monitor_gain.load(Ordering::Acquire) as f32 * 0.001;
            mixer.mix_into(&mut scratch, mg);
            let active = mixer.active_voices();
            shared.playing.store(active, Ordering::Relaxed);

            if active == 0 {
                if disconnected {
                    break;
                }
                let since = *idle_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= MONITOR_IDLE_RELEASE {
                    if shared.try_retire(&cmds, &mut mixer) {
                        break;
                    }
                    idle_since = None;
                    continue;
                }
            } else {
                idle_since = None;
            }

            std::thread::sleep(Duration::from_millis(10));
        }

        shared.playing.store(0, Ordering::Relaxed);
        shared.store_status(VirtualMicStatus::Off);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_when_no_cable() {
        let cable = CableInfo {
            detected: false,
            device_id: None,
            is_default_output: false,
            input_name: None,
        };
        assert_eq!(status_for(&cable, true), VirtualMicStatus::NoCable);
        assert_eq!(status_for(&cable, false), VirtualMicStatus::NoCable);
    }

    #[test]
    fn mac_cables_are_ranked_and_other_devices_ignored() {
        assert_eq!(mac_cable_rank("com.vbaudio.vbcable:0", "Renamed"), Some(1));
        assert_eq!(mac_cable_rank("BlackHole2ch_UID", "BlackHole 2ch"), Some(0));
        assert_eq!(mac_cable_rank("BlackHole16ch_UID", "BlackHole 16ch"), Some(2));
        assert_eq!(mac_cable_rank("BuiltInSpeakerDevice", "MacBook Pro Speakers"), None);
        assert_eq!(mac_cable_rank("NullAudioDevice_UID", "Null Audio Device"), None);
    }

    #[test]
    fn status_when_cable_is_default_output() {
        let cable = CableInfo {
            detected: true,
            device_id: Some("cable-id".into()),
            is_default_output: true,
            input_name: None,
        };
        assert_eq!(
            status_for(&cable, true),
            VirtualMicStatus::CableIsDefaultOutput
        );
    }

    #[test]
    fn status_when_mic_missing() {
        let cable = CableInfo {
            detected: true,
            device_id: Some("cable-id".into()),
            is_default_output: false,
            input_name: None,
        };
        assert_eq!(status_for(&cable, false), VirtualMicStatus::MicMissing);
    }

    #[test]
    fn status_ok() {
        let cable = CableInfo {
            detected: true,
            device_id: Some("cable-id".into()),
            is_default_output: false,
            input_name: None,
        };
        assert_eq!(status_for(&cable, true), VirtualMicStatus::Starting);
    }

    #[test]
    fn cable_rank_accepts_renamed_endpoint_and_prefers_cable_input() {
        assert_eq!(cable_rank("CABLE Input (VB-Audio Virtual Cable)"), Some(0));
        assert_eq!(cable_rank("Speakers (2- VB-Audio Virtual Cable)"), Some(1));
        assert_eq!(cable_rank("CABLE In 16 Ch (2- VB-Audio Virtual Cable)"), Some(2));
        assert_eq!(cable_rank("CABLE In 16ch (VB-Audio Virtual Cable)"), Some(2));
        assert_eq!(cable_rank("Speakers (Realtek(R) Audio)"), None);
    }

    #[test]
    fn idle_retire_never_drops_a_raced_play() {
        let shared = OutputShared::new();
        let (tx, rx) = std::sync::mpsc::sync_channel::<MixCmd>(4);
        let mut mixer = Mixer::new();
        let pcm: crate::media::soundboard::sounds::Pcm = Arc::from(vec![0.5_f32; 8]);

        // A play that lands before the retire check keeps the thread alive and is applied.
        assert!(shared
            .send_if_alive(&tx, MixCmd::Play { slot: 1, pcm: Arc::clone(&pcm), gain: 1.0 })
            .is_ok());
        assert!(!shared.try_retire(&rx, &mut mixer));
        assert_eq!(mixer.active_voices(), 1);

        // Once retired, the engine gets the command back to respawn with it.
        mixer.apply(MixCmd::StopAll);
        assert!(shared.try_retire(&rx, &mut mixer));
        assert!(shared
            .send_if_alive(&tx, MixCmd::Play { slot: 1, pcm, gain: 1.0 })
            .is_err());
    }
}
