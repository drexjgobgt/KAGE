//! Zero-allocation soundboard voice mixer, peak limiter, and device retry backoff.

use super::sounds::Pcm;

pub const MAX_VOICES: usize = 8;

pub enum MixCmd {
    Play { slot: u64, pcm: Pcm, gain: f32 },
    Stop { slot: u64 },
    StopAll,
}

pub fn slot_key(slot_id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in slot_id.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

struct Voice {
    slot: u64,
    pcm: Pcm,
    pos: usize,
    gain: f32,
    started_seq: u64,
}

pub struct Mixer {
    voices: [Option<Voice>; MAX_VOICES],
    limiter_gain: f32,
    seq: u64,
}

impl Default for Mixer {
    fn default() -> Self {
        Self::new()
    }
}

impl Mixer {
    pub fn new() -> Self {
        Self {
            voices: std::array::from_fn(|_| None),
            limiter_gain: 1.0,
            seq: 0,
        }
    }

    pub fn apply(&mut self, cmd: MixCmd) {
        match cmd {
            MixCmd::Play { slot, pcm, gain } => {
                if pcm.is_empty() {
                    return;
                }
                self.seq = self.seq.wrapping_add(1);
                let voice = Voice {
                    slot,
                    pcm,
                    pos: 0,
                    gain: gain.max(0.0),
                    started_seq: self.seq,
                };

                // Restart in place if the same slot is already playing.
                if let Some(existing) = self
                    .voices
                    .iter_mut()
                    .find(|v| v.as_ref().is_some_and(|x| x.slot == slot))
                {
                    *existing = Some(voice);
                    return;
                }

                // Use the first free slot if available.
                if let Some(empty) = self.voices.iter_mut().find(|v| v.is_none()) {
                    *empty = Some(voice);
                    return;
                }

                // Otherwise evict the oldest active voice.
                if let Some((oldest_idx, _)) = self
                    .voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| v.as_ref().map_or(0, |x| x.started_seq))
                {
                    self.voices[oldest_idx] = Some(voice);
                }
            }
            MixCmd::Stop { slot } => {
                for v in &mut self.voices {
                    if v.as_ref().is_some_and(|x| x.slot == slot) {
                        *v = None;
                    }
                }
            }
            MixCmd::StopAll => {
                for v in &mut self.voices {
                    *v = None;
                }
            }
        }
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.is_some()).count()
    }

    pub fn is_idle(&self) -> bool {
        self.voices.iter().all(|v| v.is_none())
    }

    /// Adds voices * master into `out` (interleaved stereo), then limits so |s| <= 1.0. No allocation.
    pub fn mix_into(&mut self, out: &mut [f32], master: f32) {
        let master = master.max(0.0);
        for voice_slot in &mut self.voices {
            if let Some(v) = voice_slot {
                let avail = v.pcm.len().saturating_sub(v.pos);
                let n = avail.min(out.len());
                let scale = v.gain * master;
                let src = &v.pcm[v.pos..v.pos + n];
                for (dst, &s) in out[..n].iter_mut().zip(src.iter()) {
                    *dst += s * scale;
                }
                v.pos += n;
                if v.pos >= v.pcm.len() {
                    *voice_slot = None;
                }
            }
        }

        let mut peak = 0.0_f32;
        for s in out.iter_mut() {
            if !s.is_finite() {
                *s = 0.0;
            } else {
                peak = peak.max(s.abs());
            }
        }

        let target = if peak > 0.98 {
            (0.98 / peak).min(1.0)
        } else {
            1.0
        };
        if target < self.limiter_gain {
            self.limiter_gain = target;
        }
        if self.limiter_gain < 1.0 || peak > 1.0 {
            for s in out.iter_mut() {
                *s = (*s * self.limiter_gain).clamp(-1.0, 1.0);
                if self.limiter_gain < target {
                    self.limiter_gain = (self.limiter_gain + 0.0005).min(target);
                }
            }
        }
    }
}

pub fn next_backoff_ms(prev: Option<u64>) -> u64 {
    match prev {
        None => 2_000,
        Some(ms) => ms.saturating_mul(2).clamp(2_000, 30_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_and_finishes() {
        let mut mixer = Mixer::new();
        let pcm: Pcm = vec![0.5_f32; 8].into(); // 4 stereo frames
        mixer.apply(MixCmd::Play {
            slot: 1,
            pcm,
            gain: 1.0,
        });
        let mut out = vec![0.0_f32; 16];
        mixer.mix_into(&mut out, 1.0);
        for &s in &out[..8] {
            assert!((s - 0.5).abs() < 1e-6, "expected 0.5, got {s}");
        }
        for &s in &out[8..] {
            assert!((s - 0.0).abs() < 1e-6, "expected 0.0, got {s}");
        }
        assert!(mixer.is_idle());
    }

    #[test]
    fn same_slot_restart_does_not_stack() {
        let mut mixer = Mixer::new();
        let pcm: Pcm = vec![0.25_f32; 100].into();
        for _ in 0..10 {
            mixer.apply(MixCmd::Play {
                slot: 1,
                pcm: pcm.clone(),
                gain: 1.0,
            });
        }
        assert_eq!(mixer.active_voices(), 1);
    }

    #[test]
    fn oldest_dropped_beyond_eight() {
        let mut mixer = Mixer::new();
        let pcm: Pcm = vec![0.1_f32; 100].into();
        for slot in 1..=9u64 {
            mixer.apply(MixCmd::Play {
                slot,
                pcm: pcm.clone(),
                gain: 1.0,
            });
        }
        assert_eq!(mixer.active_voices(), 8);
        mixer.apply(MixCmd::Stop { slot: 1 });
        assert_eq!(mixer.active_voices(), 8);
    }

    #[test]
    fn stop_all_clears() {
        let mut mixer = Mixer::new();
        let pcm: Pcm = vec![0.2_f32; 64].into();
        mixer.apply(MixCmd::Play {
            slot: 1,
            pcm: pcm.clone(),
            gain: 1.0,
        });
        mixer.apply(MixCmd::Play {
            slot: 2,
            pcm,
            gain: 1.0,
        });
        mixer.apply(MixCmd::StopAll);
        assert!(mixer.is_idle());
    }

    #[test]
    fn limiter_never_exceeds_unity() {
        let mut mixer = Mixer::new();
        let pcm: Pcm = vec![1.0_f32; 256].into();
        for slot in 1..=8u64 {
            mixer.apply(MixCmd::Play {
                slot,
                pcm: pcm.clone(),
                gain: 1.0,
            });
        }
        let mut out = vec![0.0_f32; 256];
        mixer.mix_into(&mut out, 1.0);
        for &s in &out {
            assert!(s.abs() <= 1.0, "sample exceeded unity: {s}");
            assert!(s > 0.0, "expected positive limited signal, got {s}");
        }
    }

    #[test]
    fn master_and_slot_gain_scale() {
        let mut mixer = Mixer::new();
        let pcm: Pcm = vec![1.0_f32; 16].into();
        mixer.apply(MixCmd::Play {
            slot: 1,
            pcm,
            gain: 0.5,
        });
        let mut out = vec![0.0_f32; 16];
        mixer.mix_into(&mut out, 0.5);
        for &s in &out {
            assert!((s - 0.25).abs() < 1e-6, "expected 0.25, got {s}");
        }
    }

    #[test]
    fn backoff_sequence() {
        assert_eq!(next_backoff_ms(None), 2000);
        assert_eq!(next_backoff_ms(Some(2000)), 4000);
        assert_eq!(next_backoff_ms(Some(16000)), 30000);
        assert_eq!(next_backoff_ms(Some(30000)), 30000);
    }
}
