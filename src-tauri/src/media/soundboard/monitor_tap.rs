//! Carries the sounds KAGE plays to the user's headphones into the clip being recorded.
//!
//! Windows loopback hears KAGE's own playback, so monitored sounds land in clips there.
//! macOS capture excludes KAGE itself, and must keep doing so: including it would also record
//! the Virtual Mic feed and double the user's voice. The monitor therefore hands its mix to the
//! recorder directly.

use std::collections::VecDeque;

use parking_lot::Mutex;

/// Start mixing only once this much is queued, so jitter between the two threads cannot leave
/// holes in the sound (30 ms of 48 kHz stereo).
const PRIME: usize = 1440 * 2;
/// 500 ms. Only reached when the recorder stops reading.
const MAX: usize = 24_000 * 2;
/// Mix calls without new sound before a short unprimed tail is played out anyway.
const FLUSH_AFTER: u32 = 3;

pub struct MonitorTap {
    inner: Mutex<Inner>,
}

struct Inner {
    recording: bool,
    queue: VecDeque<f32>,
    primed: bool,
    reads_since_push: u32,
}

impl MonitorTap {
    const fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                recording: false,
                queue: VecDeque::new(),
                primed: false,
                reads_since_push: 0,
            }),
        }
    }

    /// Turns the tap on while a recording wants monitored sounds. Off drops and frees the queue.
    pub fn set_recording(&self, on: bool) {
        let mut t = self.inner.lock();
        if t.recording == on {
            return;
        }
        t.recording = on;
        t.queue = VecDeque::new();
        t.primed = false;
    }

    /// Monitor side: the samples just sent to the headphones.
    pub fn push(&self, samples: &[f32]) {
        let mut t = self.inner.lock();
        if !t.recording {
            return;
        }
        t.queue.extend(samples);
        t.reads_since_push = 0;
        let excess = t.queue.len().saturating_sub(MAX);
        t.queue.drain(..excess);
    }

    /// Recorder side: adds queued sound on top of captured system audio.
    pub fn mix_into(&self, out: &mut [f32]) {
        let mut t = self.inner.lock();
        if t.queue.is_empty() {
            return;
        }
        t.reads_since_push += 1;
        if !t.primed && t.queue.len() < PRIME && t.reads_since_push < FLUSH_AFTER {
            return;
        }
        let n = out.len().min(t.queue.len());
        for (o, s) in out.iter_mut().zip(t.queue.drain(..n)) {
            *o += s;
        }
        t.primed = !t.queue.is_empty();
    }
}

/// One monitor and one recorder exist per process.
#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
pub static MONITOR_TAP: MonitorTap = MonitorTap::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_reaches_the_recording_once_and_without_gaps() {
        let tap = MonitorTap::new();
        tap.set_recording(true);
        let mut recorded = Vec::new();
        // 10 ms pushes against 20 ms reads, the real cadence of the two threads.
        for step in 0..100 {
            tap.push(&[0.25; 960]);
            if step % 2 == 1 {
                let mut block = [0.1; 1920];
                tap.mix_into(&mut block);
                recorded.extend_from_slice(&block);
            }
        }
        for _ in 0..10 {
            let mut block = [0.1; 1920];
            tap.mix_into(&mut block);
            recorded.extend_from_slice(&block);
        }
        let loud: Vec<usize> = (0..recorded.len())
            .filter(|&i| recorded[i] > 0.3)
            .collect();
        assert_eq!(loud.len(), 96_000, "every pushed sample is recorded once");
        assert_eq!(
            loud.last().unwrap() - loud[0] + 1,
            96_000,
            "the sound is contiguous"
        );
    }

    #[test]
    fn short_sound_is_not_stuck_waiting_for_more() {
        let tap = MonitorTap::new();
        tap.set_recording(true);
        tap.push(&[0.5; 100]);
        let mut total = 0.0;
        for _ in 0..5 {
            let mut block = [0.0; 960];
            tap.mix_into(&mut block);
            total += block.iter().sum::<f32>();
        }
        assert_eq!(total, 50.0);
    }

    #[test]
    fn nothing_is_kept_while_not_recording() {
        let tap = MonitorTap::new();
        tap.push(&[0.5; 960]);
        tap.set_recording(true);
        let mut block = [0.0; 960];
        for _ in 0..5 {
            tap.mix_into(&mut block);
        }
        assert!(block.iter().all(|&s| s == 0.0));
    }
}
