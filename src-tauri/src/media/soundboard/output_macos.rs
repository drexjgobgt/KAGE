//! CoreAudio Virtual Mic and monitor loops. Same shape and limits as the WASAPI loops in
//! `output.rs`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::mixer::{next_backoff_ms, MixCmd, Mixer};
use super::monitor_tap::MONITOR_TAP;
use super::output::{mac_cable_rank, status_for, CableInfo, OutputShared, VirtualMicStatus};
use crate::media::denoise::{MicDenoiseProcessor, MicDenoiseShared};
use crate::media::macos_hal::{
    default_output_id, duplex_devices, use_audio_thread_qos, HalDevice, HalMic, HalRender,
};

/// 30 ms absorbs microphone buffers arriving 10 ms apart, one 10 ms denoiser block and a late wake-up.
const VMIC_PRIME_FRAMES: usize = 1440;
/// Same 60 ms latency ceiling as Windows.
const VMIC_MAX_FRAMES: usize = 2880;
const MONITOR_PRIME_FRAMES: usize = 480;
/// The monitor keeps 60 ms queued. A sound starts at the front of an empty queue, so this delays
/// only stopping, not starting.
const MONITOR_TARGET_FRAMES: usize = 2880;
const MONITOR_IDLE_RELEASE: Duration = Duration::from_secs(2);
const LOOP_SLEEP: Duration = Duration::from_millis(5);

fn find_cable() -> Option<HalDevice> {
    duplex_devices()
        .into_iter()
        .filter_map(|d| Some((mac_cable_rank(&d.uid, &d.name)?, d)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, d)| d)
}

fn cable_info(cable: Option<&HalDevice>) -> CableInfo {
    CableInfo {
        detected: cable.is_some(),
        device_id: cable.map(|c| c.uid.clone()),
        is_default_output: cable.is_some_and(|c| default_output_id() == Some(c.id)),
        input_name: cable.map(|c| c.name.clone()),
    }
}

pub(super) fn detect_cable() -> CableInfo {
    cable_info(find_cable().as_ref())
}

fn sleep_interruptible(total_ms: u64, shared: &OutputShared) {
    let until = Instant::now() + Duration::from_millis(total_ms);
    while Instant::now() < until && !shared.stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Applies queued commands. Returns false once the engine dropped its sender.
fn apply_commands(cmds: &Receiver<MixCmd>, mixer: &mut Mixer) -> bool {
    loop {
        match cmds.try_recv() {
            Ok(cmd) => mixer.apply(cmd),
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        }
    }
}

type Failure = (VirtualMicStatus, Option<String>);

fn open_devices(mic_id: Option<&str>) -> Result<(HalMic, HalRender), Failure> {
    let device = find_cable();
    let cable = cable_info(device.as_ref());
    let blocked = status_for(&cable, true);
    let Some(device) = device else {
        return Err((blocked, None));
    };
    if cable.is_default_output {
        return Err((
            blocked,
            Some(format!(
                "{} is set as your Mac's sound output. Switch it back to your headphones.",
                device.name
            )),
        ));
    }
    let mic = HalMic::open(mic_id, Some(&device.uid))
        .map_err(|e| (VirtualMicStatus::MicMissing, Some(e)))?;
    let render = HalRender::open(Some(device.id), VMIC_PRIME_FRAMES, VMIC_MAX_FRAMES).map_err(|e| {
        (
            VirtualMicStatus::Error,
            Some(format!("{} output unavailable: {e}", device.name)),
        )
    })?;
    Ok((mic, render))
}

pub(super) fn run_virtual_mic(
    mic_id: Option<String>,
    cmds: Receiver<MixCmd>,
    friends_gain: Arc<AtomicU32>,
    denoise: Arc<MicDenoiseShared>,
    shared: Arc<OutputShared>,
) {
    use_audio_thread_qos();
    let mut raw: Vec<f32> = Vec::with_capacity(8192);
    let mut out: Vec<f32> = Vec::with_capacity(8192);
    let mut processor = MicDenoiseProcessor::new();
    let mut mixer = Mixer::new();
    let mut backoff_ms: Option<u64> = None;
    let mut connected = true;

    while connected && !shared.stop.load(Ordering::Acquire) {
        connected = apply_commands(&cmds, &mut mixer);

        let failure = match open_devices(mic_id.as_deref()) {
            Err(failure) => failure,
            Ok((mut mic, mut render)) => {
                backoff_ms = None;
                *shared.last_error.lock() = None;
                shared.store_status(VirtualMicStatus::Running);

                let failure = loop {
                    if shared.stop.load(Ordering::Acquire) || !connected {
                        break None;
                    }
                    connected = apply_commands(&cmds, &mut mixer);

                    raw.clear();
                    if !mic.drain(&mut raw) {
                        break Some((
                            VirtualMicStatus::MicMissing,
                            Some("Microphone disconnected".to_string()),
                        ));
                    }
                    if !raw.is_empty() {
                        out.clear();
                        processor.process_stereo(&raw, &denoise, &mut out);
                        let gain = friends_gain.load(Ordering::Acquire) as f32 * 0.001;
                        mixer.mix_into(&mut out, gain);
                        render.write(&out);
                    }
                    shared
                        .playing
                        .store(mixer.active_voices(), Ordering::Relaxed);
                    if !render.is_alive() {
                        break Some((
                            VirtualMicStatus::Error,
                            Some("Virtual cable output lost".to_string()),
                        ));
                    }
                    std::thread::sleep(LOOP_SLEEP);
                };
                processor.reset(&denoise);
                match failure {
                    Some(failure) => failure,
                    None => break,
                }
            }
        };

        let (status, message) = failure;
        shared.store_status(status);
        *shared.last_error.lock() = message;
        shared.playing.store(0, Ordering::Relaxed);
        denoise.reset_meter();
        let wait = next_backoff_ms(backoff_ms);
        backoff_ms = Some(wait);
        sleep_interruptible(wait, &shared);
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
    use_audio_thread_qos();
    let open = || HalRender::open(None, MONITOR_PRIME_FRAMES, MONITOR_TARGET_FRAMES * 2);
    let mut render = match open() {
        Ok(r) => r,
        Err(e) => {
            *shared.last_error.lock() = Some(format!("Speaker/headphone output unavailable: {e}"));
            shared.store_status(VirtualMicStatus::Error);
            return;
        }
    };
    *shared.last_error.lock() = None;
    shared.store_status(VirtualMicStatus::Running);

    let mut block = [0.0_f32; MONITOR_TARGET_FRAMES * 2];
    let mut mixer = Mixer::new();
    let mut idle_since: Option<Instant> = None;

    while !shared.stop.load(Ordering::Acquire) {
        let connected = apply_commands(&cmds, &mut mixer);
        let active = mixer.active_voices();
        shared.playing.store(active, Ordering::Relaxed);

        if active == 0 {
            if !connected {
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
            let frames = MONITOR_TARGET_FRAMES.saturating_sub(render.queued_frames());
            if frames > 0 {
                let block = &mut block[..frames * 2];
                block.fill(0.0);
                mixer.mix_into(block, monitor_gain.load(Ordering::Acquire) as f32 * 0.001);
                render.write(block);
                MONITOR_TAP.push(block);
            }
        }

        if !render.is_alive() {
            match open() {
                Ok(r) => render = r,
                Err(_) => break,
            }
        }
        std::thread::sleep(LOOP_SLEEP);
    }

    shared.playing.store(0, Ordering::Relaxed);
    shared.store_status(VirtualMicStatus::Off);
}
