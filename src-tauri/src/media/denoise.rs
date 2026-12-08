//! Krisp/Discord-grade microphone noise suppression & voice activity gate.
//!
//! Architecture:
//! - Lock-free configuration & live meter telemetry via [`MicDenoiseShared`]
//!   atomics shared between `CaptureEngine` and the Windows WASAPI audio thread.
//! - Zero steady-state heap allocations in [`MicDenoiseProcessor::process_stereo`]:
//!   fixed stack-sized 480-sample (10 ms @ 48 kHz) channel work buffers plus a
//!   bounded pre-allocated stereo FIFO shifted in-place with `copy_within`.
//! - Smart mono vs. true-stereo RNNoise (`nnnoiseless::DenoiseState`) execution:
//!   mono-identical stereo microphone inputs run RNNoise once per 10 ms block
//!   instead of twice, halving CPU cost for 99% of USB/headset microphones.
//! - Immediate memory release: disabling neural suppression & auto-VAD drops
//!   `DenoiseState` boxes immediately.

use std::f64::consts::{FRAC_1_SQRT_2, PI};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};

/// Audio sample rate processed by the microphone DSP pipeline (48 kHz).
pub const DENOISE_SAMPLE_RATE: u32 = 48_000;

/// Single-channel frame size required by RNNoise (480 samples = 10 ms @ 48 kHz).
pub const RNN_FRAME: usize = DenoiseState::FRAME_SIZE;

const _: () = assert!(RNN_FRAME == 480, "nnnoiseless FRAME_SIZE must be 480");

/// Interleaved stereo samples in one 10 ms RNNoise block (`480 * 2 = 960`).
pub const STEREO_BLOCK: usize = RNN_FRAME * 2;

/// Initial and steady-state FIFO capacity (`4` blocks = 40 ms of stereo f32).
const FIFO_INIT_CAP: usize = STEREO_BLOCK * 4;

/// Hard upper bound on FIFO length (`8` blocks = 80 ms) as a safety invariant.
const FIFO_MAX_LEN: usize = STEREO_BLOCK * 8;

/// Minimum dBFS floor reported by the live microphone meter.
pub const METER_FLOOR_DB: f32 = -75.0;

/// Real-time microphone DSP configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MicDenoiseConfig {
    /// Neural RNNoise background noise suppression enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Wet/dry suppression strength (`0..=100`).
    #[serde(default = "default_suppression_strength")]
    pub suppression_strength: u32,
    /// Discord-style voice activity / input sensitivity gate enabled.
    #[serde(default = "default_true")]
    pub voice_gate: bool,
    /// Auto Input Sensitivity using RNNoise neural VAD + adaptive floor.
    #[serde(default = "default_true")]
    pub gate_auto: bool,
    /// Auto gate sensitivity (`0..=100`; higher = stricter rejection).
    #[serde(default = "default_gate_sensitivity")]
    pub gate_sensitivity: u32,
    /// Manual gate threshold in dBFS (`-70..=-10`) when `gate_auto == false`.
    #[serde(default = "default_gate_threshold_db")]
    pub gate_threshold_db: i32,
    /// Gate hold duration in milliseconds (`20..=500`) before release begins.
    #[serde(default = "default_gate_hold_ms")]
    pub gate_hold_ms: u32,
    /// 80 Hz 2nd-order Butterworth high-pass rumble/plosive filter.
    #[serde(default = "default_true")]
    pub highpass_filter: bool,
}

fn default_true() -> bool {
    true
}

fn default_suppression_strength() -> u32 {
    90
}

fn default_gate_sensitivity() -> u32 {
    55
}

fn default_gate_threshold_db() -> i32 {
    -45
}

fn default_gate_hold_ms() -> u32 {
    120
}

impl Default for MicDenoiseConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            suppression_strength: 90,
            voice_gate: true,
            gate_auto: true,
            gate_sensitivity: 55,
            gate_threshold_db: -45,
            gate_hold_ms: 120,
            highpass_filter: true,
        }
    }
}

impl MicDenoiseConfig {
    /// Returns a copy with every numeric parameter clamped to its valid range.
    #[inline]
    pub fn clamped(self) -> Self {
        Self {
            enabled: self.enabled,
            suppression_strength: self.suppression_strength.min(100),
            voice_gate: self.voice_gate,
            gate_auto: self.gate_auto,
            gate_sensitivity: self.gate_sensitivity.min(100),
            gate_threshold_db: self.gate_threshold_db.clamp(-70, -10),
            gate_hold_ms: self.gate_hold_ms.clamp(20, 500),
            highpass_filter: self.highpass_filter,
        }
    }

    /// Whether any DSP stage (RNNoise, gate, or high-pass) is currently active.
    #[inline]
    pub fn any_processing_active(self) -> bool {
        self.enabled || self.voice_gate || self.highpass_filter
    }

    /// Whether neural RNNoise inference is required (either for audio denoising
    /// or for Auto Input Sensitivity neural VAD).
    #[inline]
    pub fn needs_rnn(self) -> bool {
        self.enabled || (self.voice_gate && self.gate_auto)
    }
}

/// Live microphone telemetry snapshot for UI meters & engine stats.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MicMeterSnapshot {
    pub active: bool,
    pub denoise_active: bool,
    pub input_db: f32,
    pub output_db: f32,
    pub vad_prob: f32,
    pub gate_open: bool,
}

impl Default for MicMeterSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            denoise_active: false,
            input_db: METER_FLOOR_DB,
            output_db: METER_FLOOR_DB,
            vad_prob: 0.0,
            gate_open: false,
        }
    }
}

/// Lock-free atomic bridge shared via `Arc<MicDenoiseShared>` between
/// `CaptureEngine` (settings / UI telemetry) and `AudioCapture` (real-time DSP).
pub struct MicDenoiseShared {
    // Config atomics
    enabled: AtomicBool,
    suppression_strength: AtomicU32,
    voice_gate: AtomicBool,
    gate_auto: AtomicBool,
    gate_sensitivity: AtomicU32,
    gate_threshold_db: AtomicI32,
    gate_hold_ms: AtomicU32,
    highpass_filter: AtomicBool,

    // Meter atomics (updated once per 10 ms block with Ordering::Relaxed)
    meter_active: AtomicBool,
    meter_denoise_active: AtomicBool,
    meter_input_db_tenths: AtomicI32,
    meter_output_db_tenths: AtomicI32,
    meter_vad_milli: AtomicU32,
    meter_gate_open: AtomicBool,
}

impl Default for MicDenoiseShared {
    fn default() -> Self {
        Self::new(MicDenoiseConfig::default())
    }
}

impl MicDenoiseShared {
    pub fn new(cfg: MicDenoiseConfig) -> Self {
        let cfg = cfg.clamped();
        Self {
            enabled: AtomicBool::new(cfg.enabled),
            suppression_strength: AtomicU32::new(cfg.suppression_strength),
            voice_gate: AtomicBool::new(cfg.voice_gate),
            gate_auto: AtomicBool::new(cfg.gate_auto),
            gate_sensitivity: AtomicU32::new(cfg.gate_sensitivity),
            gate_threshold_db: AtomicI32::new(cfg.gate_threshold_db),
            gate_hold_ms: AtomicU32::new(cfg.gate_hold_ms),
            highpass_filter: AtomicBool::new(cfg.highpass_filter),
            meter_active: AtomicBool::new(false),
            meter_denoise_active: AtomicBool::new(false),
            meter_input_db_tenths: AtomicI32::new(-750),
            meter_output_db_tenths: AtomicI32::new(-750),
            meter_vad_milli: AtomicU32::new(0),
            meter_gate_open: AtomicBool::new(false),
        }
    }

    /// Reads the latest configuration lock-free.
    #[inline]
    pub fn load_config(&self) -> MicDenoiseConfig {
        MicDenoiseConfig {
            enabled: self.enabled.load(Ordering::Relaxed),
            suppression_strength: self.suppression_strength.load(Ordering::Relaxed),
            voice_gate: self.voice_gate.load(Ordering::Relaxed),
            gate_auto: self.gate_auto.load(Ordering::Relaxed),
            gate_sensitivity: self.gate_sensitivity.load(Ordering::Relaxed),
            gate_threshold_db: self.gate_threshold_db.load(Ordering::Relaxed),
            gate_hold_ms: self.gate_hold_ms.load(Ordering::Relaxed),
            highpass_filter: self.highpass_filter.load(Ordering::Relaxed),
        }
        .clamped()
    }

    /// Stores a new configuration lock-free, clamping all ranges safely.
    pub fn store_config(&self, cfg: MicDenoiseConfig) {
        let cfg = cfg.clamped();
        self.enabled.store(cfg.enabled, Ordering::Relaxed);
        self.suppression_strength
            .store(cfg.suppression_strength, Ordering::Relaxed);
        self.voice_gate.store(cfg.voice_gate, Ordering::Relaxed);
        self.gate_auto.store(cfg.gate_auto, Ordering::Relaxed);
        self.gate_sensitivity
            .store(cfg.gate_sensitivity, Ordering::Relaxed);
        self.gate_threshold_db
            .store(cfg.gate_threshold_db, Ordering::Relaxed);
        self.gate_hold_ms
            .store(cfg.gate_hold_ms, Ordering::Relaxed);
        self.highpass_filter
            .store(cfg.highpass_filter, Ordering::Relaxed);
    }

    /// Publishes live meter values (called once per 10 ms DSP block).
    #[inline]
    pub fn update_meter(
        &self,
        active: bool,
        denoise_active: bool,
        input_db: f32,
        output_db: f32,
        vad_prob: f32,
        gate_open: bool,
    ) {
        let in_tenths = (clamp_db(input_db) * 10.0).round() as i32;
        let out_tenths = (clamp_db(output_db) * 10.0).round() as i32;
        let vad_milli = (clamp_unit(vad_prob) * 1000.0).round() as u32;

        self.meter_active.store(active, Ordering::Relaxed);
        self.meter_denoise_active
            .store(denoise_active, Ordering::Relaxed);
        self.meter_input_db_tenths
            .store(in_tenths.clamp(-750, 0), Ordering::Relaxed);
        self.meter_output_db_tenths
            .store(out_tenths.clamp(-750, 0), Ordering::Relaxed);
        self.meter_vad_milli
            .store(vad_milli.min(1000), Ordering::Relaxed);
        self.meter_gate_open.store(gate_open, Ordering::Relaxed);
    }

    /// Resets all live meter readings when the mic stops, mutes, or disconnects.
    pub fn reset_meter(&self) {
        self.meter_active.store(false, Ordering::Relaxed);
        self.meter_denoise_active.store(false, Ordering::Relaxed);
        self.meter_input_db_tenths.store(-750, Ordering::Relaxed);
        self.meter_output_db_tenths.store(-750, Ordering::Relaxed);
        self.meter_vad_milli.store(0, Ordering::Relaxed);
        self.meter_gate_open.store(false, Ordering::Relaxed);
    }

    /// Takes a lock-free snapshot of the live microphone telemetry.
    pub fn snapshot_meter(&self) -> MicMeterSnapshot {
        let input_db = (self.meter_input_db_tenths.load(Ordering::Relaxed) as f32 * 0.1)
            .clamp(METER_FLOOR_DB, 0.0);
        let output_db = (self.meter_output_db_tenths.load(Ordering::Relaxed) as f32 * 0.1)
            .clamp(METER_FLOOR_DB, 0.0);
        let vad_prob =
            (self.meter_vad_milli.load(Ordering::Relaxed) as f32 * 0.001).clamp(0.0, 1.0);
        MicMeterSnapshot {
            active: self.meter_active.load(Ordering::Relaxed),
            denoise_active: self.meter_denoise_active.load(Ordering::Relaxed),
            input_db,
            output_db,
            vad_prob,
            gate_open: self.meter_gate_open.load(Ordering::Relaxed),
        }
    }
}

/// 2nd-order 80 Hz Butterworth high-pass biquad filter at 48 kHz using
/// Direct Form II Transposed with f64 internal state to eliminate low-frequency
/// quantization noise, denormals, and NaN propagation.
#[derive(Debug, Clone, Copy)]
struct HighPassBiquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl HighPassBiquad {
    fn new_80hz_48khz() -> Self {
        let fc = 80.0_f64;
        let fs = DENOISE_SAMPLE_RATE as f64;
        let q = FRAC_1_SQRT_2;
        let w0 = 2.0 * PI * fc / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q);
        let a0 = 1.0 + alpha;
        let b0 = ((1.0 + cos_w0) * 0.5) / a0;
        let b1 = -(1.0 + cos_w0) / a0;
        let b2 = ((1.0 + cos_w0) * 0.5) / a0;
        let a1 = (-2.0 * cos_w0) / a0;
        let a2 = (1.0 - alpha) / a0;
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

#[inline]
fn clamp_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(METER_FLOOR_DB, 0.0)
    } else {
        METER_FLOOR_DB
    }
}

#[inline]
fn clamp_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn rms_to_db(sum_sq: f32, count: usize) -> f32 {
    if count == 0 || !sum_sq.is_finite() || sum_sq <= 0.0 {
        return METER_FLOOR_DB;
    }
    let rms = (sum_sq / count as f32).sqrt();
    (20.0 * rms.max(1e-5).log10()).clamp(METER_FLOOR_DB, 0.0)
}

/// Real-time 48 kHz stereo microphone DSP processor.
///
/// Designed to run exclusively on the audio capture thread with zero heap
/// allocations in the steady-state 10 ms processing loop.
pub struct MicDenoiseProcessor {
    raw_fifo: Vec<f32>,
    in_l: [f32; RNN_FRAME],
    in_r: [f32; RNN_FRAME],
    out_l: [f32; RNN_FRAME],
    out_r: [f32; RNN_FRAME],
    scaled: [f32; RNN_FRAME],
    hp_l: HighPassBiquad,
    hp_r: HighPassBiquad,
    hp_was_enabled: bool,
    rnn_l: Option<Box<DenoiseState<'static>>>,
    rnn_r: Option<Box<DenoiseState<'static>>>,
    gate_is_open: bool,
    hold_blocks_remaining: u32,
    gate_env: f32,
    attack_coeff: f32,
    release_coeff: f32,
}

impl Default for MicDenoiseProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl MicDenoiseProcessor {
    pub fn new() -> Self {
        let attack_coeff = (-1.0_f32 / (0.003 * DENOISE_SAMPLE_RATE as f32)).exp();
        let release_coeff = (-1.0_f32 / (0.075 * DENOISE_SAMPLE_RATE as f32)).exp();
        Self {
            raw_fifo: Vec::with_capacity(FIFO_INIT_CAP),
            in_l: [0.0; RNN_FRAME],
            in_r: [0.0; RNN_FRAME],
            out_l: [0.0; RNN_FRAME],
            out_r: [0.0; RNN_FRAME],
            scaled: [0.0; RNN_FRAME],
            hp_l: HighPassBiquad::new_80hz_48khz(),
            hp_r: HighPassBiquad::new_80hz_48khz(),
            hp_was_enabled: false,
            rnn_l: None,
            rnn_r: None,
            gate_is_open: false,
            hold_blocks_remaining: 0,
            gate_env: 0.0,
            attack_coeff,
            release_coeff,
        }
    }

    /// Resets all DSP states, frees RNNoise heap buffers, clears leftover FIFO
    /// samples, and resets live meter atomics. Call on mic disconnect, mute, or stop.
    pub fn reset(&mut self, shared: &MicDenoiseShared) {
        self.raw_fifo.clear();
        self.hp_l.reset();
        self.hp_r.reset();
        self.hp_was_enabled = false;
        self.rnn_l = None;
        self.rnn_r = None;
        self.gate_is_open = false;
        self.hold_blocks_remaining = 0;
        self.gate_env = 0.0;
        shared.reset_meter();
    }

    /// Processes interleaved 48 kHz stereo `f32` samples in `[-1.0, 1.0]` and
    /// appends processed interleaved stereo samples to `out_stereo`.
    pub fn process_stereo(
        &mut self,
        new_stereo: &[f32],
        shared: &MicDenoiseShared,
        out_stereo: &mut Vec<f32>,
    ) {
        let cfg = shared.load_config();

        // Full bypass: release neural states immediately, flush leftover FIFO
        // with zero sample loss, and pass incoming audio straight through.
        if !cfg.any_processing_active() {
            self.rnn_l = None;
            self.rnn_r = None;
            if self.hp_was_enabled {
                self.hp_l.reset();
                self.hp_r.reset();
                self.hp_was_enabled = false;
            }
            self.gate_is_open = true;
            self.hold_blocks_remaining = 0;
            self.gate_env = 1.0;

            if !self.raw_fifo.is_empty() {
                out_stereo.extend_from_slice(&self.raw_fifo);
                self.raw_fifo.clear();
            }
            out_stereo.extend_from_slice(new_stereo);

            if !new_stereo.is_empty() {
                let mut sum_sq = 0.0_f32;
                for &s in new_stereo {
                    if s.is_finite() {
                        sum_sq += s * s;
                    }
                }
                let db = rms_to_db(sum_sq, new_stereo.len());
                shared.update_meter(true, false, db, db, 0.0, true);
            }
            return;
        }

        // Release RNNoise states immediately when neither neural suppression
        // nor Auto VAD gate needs neural inference.
        if !cfg.needs_rnn() {
            self.rnn_l = None;
            self.rnn_r = None;
        }

        if !cfg.highpass_filter && self.hp_was_enabled {
            self.hp_l.reset();
            self.hp_r.reset();
            self.hp_was_enabled = false;
        }

        // Guard FIFO length invariant if caller ever hands odd state.
        if self.raw_fifo.len() > FIFO_MAX_LEN {
            let keep = self.raw_fifo.len() % STEREO_BLOCK;
            let drop_count = self.raw_fifo.len() - keep;
            self.raw_fifo.copy_within(drop_count.., 0);
            self.raw_fifo.truncate(keep);
        }

        // Feed `new_stereo` in bounded chunks so `raw_fifo` never reallocates
        // beyond `FIFO_INIT_CAP`, even for oversized caller slices.
        let mut offset = 0usize;
        while offset < new_stereo.len() {
            let mut space = FIFO_INIT_CAP.saturating_sub(self.raw_fifo.len());
            // Keep stereo L/R sample pairs aligned.
            space &= !1;
            if space == 0 {
                self.drain_complete_blocks(cfg, shared, out_stereo);
                space = FIFO_INIT_CAP.saturating_sub(self.raw_fifo.len()) & !1;
                if space == 0 {
                    break;
                }
            }
            let remaining = new_stereo.len() - offset;
            let take = remaining.min(space);
            self.raw_fifo
                .extend_from_slice(&new_stereo[offset..offset + take]);
            offset += take;

            self.drain_complete_blocks(cfg, shared, out_stereo);
        }
    }

    fn drain_complete_blocks(
        &mut self,
        cfg: MicDenoiseConfig,
        shared: &MicDenoiseShared,
        out_stereo: &mut Vec<f32>,
    ) {
        let mut consumed = 0usize;
        while self.raw_fifo.len() - consumed >= STEREO_BLOCK {
            self.process_one_block(consumed, cfg, shared, out_stereo);
            consumed += STEREO_BLOCK;
        }
        if consumed > 0 {
            let leftover = self.raw_fifo.len() - consumed;
            if leftover > 0 {
                self.raw_fifo.copy_within(consumed.., 0);
            }
            self.raw_fifo.truncate(leftover);
        }
    }

    fn process_one_block(
        &mut self,
        fifo_offset: usize,
        cfg: MicDenoiseConfig,
        shared: &MicDenoiseShared,
        out_stereo: &mut Vec<f32>,
    ) {
        let block = &self.raw_fifo[fifo_offset..fifo_offset + STEREO_BLOCK];

        // Quick mono-identical check (99% of USB/headset microphones deliver L == R).
        // When mono, we run a single HPF, single RNNoise pass, and single wet/dry+gate
        // pass while keeping `hp_r` state mirrored to `hp_l` for click-free transitions.
        let mut is_mono = true;
        let mut m = 0usize;
        while m < STEREO_BLOCK {
            let diff = (block[m] - block[m + 1]).abs();
            if diff > 1e-4 || diff.is_nan() {
                is_mono = false;
                break;
            }
            m += 2;
        }

        // 1. De-interleave, sanitize, raw RMS, optional 80 Hz Butterworth high-pass,
        //    and scaled L input for RNNoise. Locals keep biquad state in registers.
        let mut raw_sum_sq = 0.0_f32;
        let mut hp_sum_sq = 0.0_f32;
        let use_hp = cfg.highpass_filter;
        let need_rnn = cfg.needs_rnn();
        if use_hp {
            self.hp_was_enabled = true;
        }

        let b0 = self.hp_l.b0;
        let b1 = self.hp_l.b1;
        let b2 = self.hp_l.b2;
        let a1 = self.hp_l.a1;
        let a2 = self.hp_l.a2;
        let mut z1l = self.hp_l.z1;
        let mut z2l = self.hp_l.z2;
        let mut z1r = self.hp_r.z1;
        let mut z2r = self.hp_r.z2;

        if is_mono {
            let mut i = 0usize;
            while i < RNN_FRAME {
                let raw = block[i * 2];
                let rl = if raw.is_finite() { raw.clamp(-1.0, 1.0) } else { 0.0 };
                raw_sum_sq += rl * rl;

                let pl = if use_hp {
                    let xl = rl as f64;
                    let mut yl = b0 * xl + z1l;
                    z1l = b1 * xl - a1 * yl + z2l;
                    z2l = b2 * xl - a2 * yl;
                    if !yl.is_finite() || yl.abs() < 1e-20 {
                        yl = 0.0;
                    }
                    yl as f32
                } else {
                    rl
                };

                self.in_l[i] = pl;
                hp_sum_sq += pl * pl;
                if need_rnn {
                    self.scaled[i] = (pl * 32767.0).clamp(-32767.0, 32767.0);
                }
                i += 1;
            }
            raw_sum_sq *= 2.0;
            hp_sum_sq *= 2.0;
            if use_hp {
                let z1 = if z1l.is_finite() && z1l.abs() >= 1e-20 { z1l } else { 0.0 };
                let z2 = if z2l.is_finite() && z2l.abs() >= 1e-20 { z2l } else { 0.0 };
                self.hp_l.z1 = z1;
                self.hp_l.z2 = z2;
                self.hp_r.z1 = z1;
                self.hp_r.z2 = z2;
            }
        } else {
            let mut i = 0usize;
            while i < RNN_FRAME {
                let raw_l = block[i * 2];
                let raw_r = block[i * 2 + 1];
                let rl = if raw_l.is_finite() { raw_l.clamp(-1.0, 1.0) } else { 0.0 };
                let rr = if raw_r.is_finite() { raw_r.clamp(-1.0, 1.0) } else { 0.0 };
                raw_sum_sq += rl * rl + rr * rr;

                let (pl, pr) = if use_hp {
                    let xl = rl as f64;
                    let mut yl = b0 * xl + z1l;
                    z1l = b1 * xl - a1 * yl + z2l;
                    z2l = b2 * xl - a2 * yl;
                    if !yl.is_finite() || yl.abs() < 1e-20 {
                        yl = 0.0;
                    }

                    let xr = rr as f64;
                    let mut yr = b0 * xr + z1r;
                    z1r = b1 * xr - a1 * yr + z2r;
                    z2r = b2 * xr - a2 * yr;
                    if !yr.is_finite() || yr.abs() < 1e-20 {
                        yr = 0.0;
                    }
                    (yl as f32, yr as f32)
                } else {
                    (rl, rr)
                };

                self.in_l[i] = pl;
                self.in_r[i] = pr;
                hp_sum_sq += pl * pl + pr * pr;
                if need_rnn {
                    self.scaled[i] = (pl * 32767.0).clamp(-32767.0, 32767.0);
                }
                i += 1;
            }
            if use_hp {
                self.hp_l.z1 = if z1l.is_finite() && z1l.abs() >= 1e-20 { z1l } else { 0.0 };
                self.hp_l.z2 = if z2l.is_finite() && z2l.abs() >= 1e-20 { z2l } else { 0.0 };
                self.hp_r.z1 = if z1r.is_finite() && z1r.abs() >= 1e-20 { z1r } else { 0.0 };
                self.hp_r.z2 = if z2r.is_finite() && z2r.abs() >= 1e-20 { z2r } else { 0.0 };
            }
        }

        let raw_input_db = rms_to_db(raw_sum_sq, STEREO_BLOCK);
        let gate_input_db = rms_to_db(hp_sum_sq, STEREO_BLOCK);

        // 2. Smart mono vs. true-stereo RNNoise inference (only when needed).
        let mut vad_prob = 0.0_f32;
        let mut denoised_db = gate_input_db;
        if need_rnn {
            let l_fresh = self.rnn_l.is_none();
            let rnn_l = self.rnn_l.get_or_insert_with(DenoiseState::new);
            let vad_l = rnn_l.process_frame(&mut self.out_l, &self.scaled);
            let mut l_sum_sq = 0.0_f32;
            let inv_scale = 1.0_f32 / 32767.0;
            let inv_frame = 1.0_f32 / RNN_FRAME as f32;
            let mut k = 0usize;
            while k < RNN_FRAME {
                let mut v = self.out_l[k] * inv_scale;
                if l_fresh {
                    // Smooth 10 ms fade-in on first frame after init to prevent any startup pop.
                    v *= k as f32 * inv_frame;
                }
                let s = if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
                self.out_l[k] = s;
                l_sum_sq += s * s;
                k += 1;
            }

            if is_mono {
                vad_prob = clamp_unit(vad_l);
                denoised_db = rms_to_db(l_sum_sq * 2.0, STEREO_BLOCK);
            } else {
                let r_fresh = self.rnn_r.is_none();
                let rnn_r = self.rnn_r.get_or_insert_with(DenoiseState::new);
                let mut k = 0usize;
                while k < RNN_FRAME {
                    self.scaled[k] = (self.in_r[k] * 32767.0).clamp(-32767.0, 32767.0);
                    k += 1;
                }
                let vad_r = rnn_r.process_frame(&mut self.out_r, &self.scaled);
                let mut r_sum_sq = 0.0_f32;
                let mut k = 0usize;
                while k < RNN_FRAME {
                    let mut v = self.out_r[k] * inv_scale;
                    if r_fresh {
                        v *= k as f32 * inv_frame;
                    }
                    let s = if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
                    self.out_r[k] = s;
                    r_sum_sq += s * s;
                    k += 1;
                }
                vad_prob = clamp_unit(vad_l.max(vad_r));
                denoised_db = rms_to_db(l_sum_sq + r_sum_sq, STEREO_BLOCK);
            }
        }

        // 3. Discord-style voice activity gate (hysteresis + hold).
        if !cfg.voice_gate {
            self.gate_is_open = true;
            self.hold_blocks_remaining = 0;
        } else {
            let should_open = if cfg.gate_auto {
                let sens = cfg.gate_sensitivity.min(100) as f32 * 0.01;
                let vad_open = 0.16 + sens * 0.64;
                let vad_keep = (vad_open - 0.18).max(0.08);
                let min_db = -62.0 + sens * 14.0;
                // Use post-RNNoise energy so stationary fan/hum suppressed by RNNoise
                // cannot hold the auto gate open on periodic motor/mains harmonics.
                let auto_energy_db = denoised_db.min(gate_input_db);
                if self.gate_is_open {
                    vad_prob >= vad_keep && auto_energy_db >= min_db - 3.0
                } else {
                    vad_prob >= vad_open && auto_energy_db >= min_db
                }
            } else {
                let thresh = cfg.gate_threshold_db.clamp(-70, -10) as f32;
                if self.gate_is_open {
                    gate_input_db >= thresh - 3.0
                } else {
                    gate_input_db >= thresh
                }
            };

            let hold_blocks = (cfg.gate_hold_ms.clamp(20, 500) + 5) / 10;
            if should_open {
                self.gate_is_open = true;
                self.hold_blocks_remaining = hold_blocks;
            } else if self.hold_blocks_remaining > 0 {
                self.hold_blocks_remaining -= 1;
                self.gate_is_open = true;
            } else {
                self.gate_is_open = false;
            }
        }

        // 4. Fused wet/dry blend + click-free attack/release envelope + stereo interleave.
        let gate_target = if !cfg.voice_gate || self.gate_is_open {
            1.0_f32
        } else {
            0.0_f32
        };
        let wet = if cfg.enabled {
            cfg.suppression_strength.min(100) as f32 * 0.01
        } else {
            0.0_f32
        };
        let dry = 1.0 - wet;

        let out_start = out_stereo.len();
        out_stereo.resize(out_start + STEREO_BLOCK, 0.0);
        let out_slice = &mut out_stereo[out_start..];
        let mut out_sum_sq = 0.0_f32;
        let mut env = self.gate_env;
        let atk = self.attack_coeff;
        let rel = self.release_coeff;

        // Fast path: gate fully closed and envelope settled at 0.0 -> buffer is already zeroed.
        if gate_target == 0.0 && env == 0.0 {
            // Nothing to write; `out_sum_sq` stays 0.0.
        } else if is_mono {
            let mut j = 0usize;
            while j < RNN_FRAME {
                if gate_target > env {
                    env = 1.0 - (1.0 - env) * atk;
                    if env > 0.9999 {
                        env = 1.0;
                    }
                } else if gate_target < env {
                    env *= rel;
                    if env < 1e-4 {
                        env = 0.0;
                    }
                }
                let sl = if wet > 0.0 {
                    if dry > 0.0 {
                        wet * self.out_l[j] + dry * self.in_l[j]
                    } else {
                        self.out_l[j]
                    }
                } else {
                    self.in_l[j]
                };
                let l = (sl * env).clamp(-1.0, 1.0);
                out_slice[j * 2] = l;
                out_slice[j * 2 + 1] = l;
                out_sum_sq += l * l;
                j += 1;
            }
            out_sum_sq *= 2.0;
        } else {
            let mut j = 0usize;
            while j < RNN_FRAME {
                if gate_target > env {
                    env = 1.0 - (1.0 - env) * atk;
                    if env > 0.9999 {
                        env = 1.0;
                    }
                } else if gate_target < env {
                    env *= rel;
                    if env < 1e-4 {
                        env = 0.0;
                    }
                }
                let (sl, sr) = if wet > 0.0 {
                    if dry > 0.0 {
                        (
                            wet * self.out_l[j] + dry * self.in_l[j],
                            wet * self.out_r[j] + dry * self.in_r[j],
                        )
                    } else {
                        (self.out_l[j], self.out_r[j])
                    }
                } else {
                    (self.in_l[j], self.in_r[j])
                };
                let l = (sl * env).clamp(-1.0, 1.0);
                let r = (sr * env).clamp(-1.0, 1.0);
                out_slice[j * 2] = l;
                out_slice[j * 2 + 1] = r;
                out_sum_sq += l * l + r * r;
                j += 1;
            }
        }
        self.gate_env = env;

        // 5. Publish live meter telemetry (Relaxed atomics, once per 10 ms).
        let output_db = rms_to_db(out_sum_sq, STEREO_BLOCK);
        shared.update_meter(
            true,
            cfg.any_processing_active(),
            raw_input_db,
            output_db,
            vad_prob,
            !cfg.voice_gate || self.gate_is_open,
        );
    }

    #[cfg(test)]
    pub(crate) fn has_rnn_state(&self) -> bool {
        self.rnn_l.is_some() || self.rnn_r.is_some()
    }

    #[cfg(test)]
    pub(crate) fn has_right_rnn_state(&self) -> bool {
        self.rnn_r.is_some()
    }

    #[cfg(test)]
    pub(crate) fn fifo_capacity(&self) -> usize {
        self.raw_fifo.capacity()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;
    use std::time::Instant;

    /// Deterministic xorshift32 PRNG producing values in `[-1.0, 1.0]`.
    fn next_noise(state: &mut u32) -> f32 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *state = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    fn rms_of(samples: &[f32]) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
        (sum_sq / samples.len() as f32).sqrt()
    }

    /// Generates a speech-like harmonic vowel burst (165 Hz fundamental + vocal
    /// formants at 500 Hz, 1300 Hz, 2400 Hz with gentle pitch vibrato).
    fn synth_speech_stereo(start_sample: usize, frames: usize, amp: f32) -> Vec<f32> {
        let mut buf = Vec::with_capacity(frames * 2);
        let fs = DENOISE_SAMPLE_RATE as f32;
        for i in 0..frames {
            let n = (start_sample + i) as f32;
            let t = n / fs;
            let f0 = 165.0 + 12.0 * (TAU * 4.5 * t).sin();
            let mut s = 0.0_f32;
            let harmonics: &[(f32, f32)] = &[
                (1.0, 0.35),
                (2.0, 0.45),
                (3.0, 0.55), // ~500 Hz F1
                (4.0, 0.30),
                (5.0, 0.18),
                (7.0, 0.28),
                (8.0, 0.38), // ~1320 Hz F2
                (9.0, 0.22),
                (14.0, 0.16), // ~2310 Hz F3
            ];
            for &(h, w) in harmonics {
                s += w * (TAU * f0 * h * t).sin();
            }
            // Syllable amplitude modulation so RNNoise sees natural speech dynamics.
            let env = 0.65 + 0.35 * (TAU * 3.0 * t).sin().abs();
            let v = (s * 0.25 * amp * env).clamp(-0.95, 0.95);
            buf.push(v);
            buf.push(v);
        }
        buf
    }

    #[test]
    fn stationary_fan_noise_and_40hz_rumble_are_heavily_attenuated() {
        let shared = MicDenoiseShared::new(MicDenoiseConfig::default());
        let mut proc = MicDenoiseProcessor::new();
        let mut rng = 0x1234_5678u32;
        let fs = DENOISE_SAMPLE_RATE as f32;

        let mut in_all = Vec::with_capacity(STEREO_BLOCK * 120);
        let mut out_all = Vec::with_capacity(STEREO_BLOCK * 120);

        // 1.2 seconds (120 x 10 ms blocks) of steady broadband fan noise + 40 Hz desk rumble.
        for blk in 0..120 {
            let mut chunk = Vec::with_capacity(STEREO_BLOCK);
            for i in 0..RNN_FRAME {
                let t = (blk * RNN_FRAME + i) as f32 / fs;
                let rumble = 0.08 * (TAU * 40.0 * t).sin();
                let hiss = 0.035 * next_noise(&mut rng);
                let s = (rumble + hiss).clamp(-1.0, 1.0);
                chunk.push(s);
                chunk.push(s);
            }
            in_all.extend_from_slice(&chunk);
            proc.process_stereo(&chunk, &shared, &mut out_all);
        }

        assert_eq!(out_all.len(), in_all.len());
        assert!(out_all.iter().all(|s| s.is_finite()));

        // Measure tail (last 500 ms, well after hold expires and RNNoise converges).
        let tail_start = 70 * STEREO_BLOCK;
        let in_rms = rms_of(&in_all[tail_start..]);
        let out_rms = rms_of(&out_all[tail_start..]);
        let attenuation_db = 20.0 * (in_rms / out_rms.max(1e-7)).log10();
        let snap = shared.snapshot_meter();

        assert!(
            attenuation_db > 18.0,
            "expected > 18 dB noise + rumble attenuation, got {attenuation_db:.1} dB (in_rms={in_rms:.5}, out_rms={out_rms:.5})"
        );
        assert!(snap.active);
        assert!(snap.denoise_active);
        assert!(
            !snap.gate_open,
            "gate must be closed on stationary noise after hold expires (vad={:.3}, in_db={:.1})",
            snap.vad_prob,
            snap.input_db
        );
        // Mono-identical mic input must only instantiate left RNNoise state.
        assert!(proc.has_rnn_state());
        assert!(!proc.has_right_rnn_state());
    }

    #[test]
    fn voice_preservation_hold_hysteresis_and_click_free_envelope() {
        // Test with manual dB gate AND auto VAD gate to verify both voice
        // preservation, 80 ms gap hold hysteresis (120 ms hold), and click-free transitions.
        let cfg = MicDenoiseConfig {
            enabled: true,
            suppression_strength: 85,
            voice_gate: true,
            gate_auto: false,
            gate_sensitivity: 55,
            gate_threshold_db: -40,
            gate_hold_ms: 120,
            highpass_filter: true,
        };
        let shared = MicDenoiseShared::new(cfg);
        let mut proc = MicDenoiseProcessor::new();

        let mut out_all = Vec::with_capacity(STEREO_BLOCK * 110);
        let mut sample_cursor = 0usize;

        // Phase 1: 300 ms (30 blocks) of synthetic speech burst -> gate opens cleanly.
        for _ in 0..30 {
            let chunk = synth_speech_stereo(sample_cursor, RNN_FRAME, 0.45);
            sample_cursor += RNN_FRAME;
            proc.process_stereo(&chunk, &shared, &mut out_all);
        }
        let snap_speaking = shared.snapshot_meter();
        assert!(snap_speaking.gate_open, "gate must open during speech");
        assert!(
            rms_of(&out_all[10 * STEREO_BLOCK..30 * STEREO_BLOCK]) > 0.02,
            "speech burst must pass through clearly"
        );

        // Phase 2: 80 ms (8 blocks) inter-word silence gap -> 120 ms hold keeps gate OPEN.
        let silence = vec![0.0_f32; STEREO_BLOCK];
        for blk in 0..8 {
            proc.process_stereo(&silence, &shared, &mut out_all);
            assert!(
                shared.snapshot_meter().gate_open,
                "120 ms hold must prevent dropout during 80 ms inter-word gap (block {blk})"
            );
        }

        // Phase 3: 150 ms (15 blocks) speech resumes -> stays continuously open.
        for _ in 0..15 {
            let chunk = synth_speech_stereo(sample_cursor, RNN_FRAME, 0.45);
            sample_cursor += RNN_FRAME;
            proc.process_stereo(&chunk, &shared, &mut out_all);
            assert!(shared.snapshot_meter().gate_open);
        }

        // Phase 4: 400 ms (40 blocks) sustained silence -> gate closes smoothly after 120 ms hold.
        for _ in 0..40 {
            proc.process_stereo(&silence, &shared, &mut out_all);
        }
        assert!(
            !shared.snapshot_meter().gate_open,
            "gate must close after sustained silence beyond hold duration"
        );
        assert!(
            rms_of(&out_all[out_all.len() - 10 * STEREO_BLOCK..]) < 1e-3,
            "output must decay smoothly to silence after gate release"
        );

        // Verify zero NaNs, zero clipping, and no sample-to-sample click jump > 0.15.
        assert!(out_all.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        let mut max_jump = 0.0_f32;
        for i in 2..out_all.len() {
            let jump = (out_all[i] - out_all[i - 2]).abs();
            if jump > max_jump {
                max_jump = jump;
            }
        }
        assert!(
            max_jump <= 0.15,
            "smooth attack/release must not produce click discontinuity > 0.15 (got {max_jump:.4})"
        );
    }

    #[test]
    fn odd_chunk_sizes_preserve_sample_count_and_bypass_flushes_and_drops_rnn() {
        let shared = MicDenoiseShared::new(MicDenoiseConfig::default());
        let mut proc = MicDenoiseProcessor::new();
        let mut out = Vec::new();
        let mut total_in = 0usize;

        // Feed arbitrary prime/odd stereo frame counts while active.
        let frame_counts = [137usize, 480, 512, 1024, 137, 251, 512, 1024];
        let mut cursor = 0usize;
        for &frames in &frame_counts {
            let chunk = synth_speech_stereo(cursor, frames, 0.35);
            cursor += frames;
            total_in += chunk.len();
            proc.process_stereo(&chunk, &shared, &mut out);
        }

        assert!(proc.has_rnn_state(), "RNNoise state should be allocated while active");
        assert!(out.len() <= total_in);
        assert!(
            total_in - out.len() < STEREO_BLOCK,
            "unflushed FIFO remainder must stay < 1 block"
        );

        // Toggle all DSP stages OFF -> must immediately flush raw_fifo and drop DenoiseState.
        shared.store_config(MicDenoiseConfig {
            enabled: false,
            voice_gate: false,
            highpass_filter: false,
            ..Default::default()
        });

        let trailing = synth_speech_stereo(cursor, 137, 0.35);
        total_in += trailing.len();
        proc.process_stereo(&trailing, &shared, &mut out);

        assert_eq!(
            out.len(),
            total_in,
            "toggling bypass must flush raw_fifo with zero sample loss"
        );
        assert!(
            !proc.has_rnn_state(),
            "disabling processing must drop DenoiseState memory immediately"
        );
        let snap = shared.snapshot_meter();
        assert!(snap.active);
        assert!(!snap.denoise_active);
        assert!(snap.gate_open);

        // Also verify that enabling only manual dB gate + HPF (no neural denoise, no auto VAD)
        // does NOT allocate DenoiseState.
        shared.store_config(MicDenoiseConfig {
            enabled: false,
            voice_gate: true,
            gate_auto: false,
            highpass_filter: true,
            ..Default::default()
        });
        let block = synth_speech_stereo(0, RNN_FRAME, 0.35);
        proc.process_stereo(&block, &shared, &mut out);
        assert!(
            !proc.has_rnn_state(),
            "manual gate + HPF without RNNoise/auto-VAD must not allocate DenoiseState"
        );
    }

    #[cfg(windows)]
    fn thread_cpu_seconds() -> f64 {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe {
            if GetThreadTimes(
                GetCurrentThread(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
            .is_ok()
            {
                let k = ((kernel.dwHighDateTime as u64) << 32) | (kernel.dwLowDateTime as u64);
                let u = ((user.dwHighDateTime as u64) << 32) | (user.dwLowDateTime as u64);
                return (k + u) as f64 * 1e-7;
            }
        }
        0.0
    }

    #[test]
    fn sixty_seconds_bounded_memory_and_realtime_speed_benchmark() {
        let shared = MicDenoiseShared::new(MicDenoiseConfig::default());
        let mut proc = MicDenoiseProcessor::new();
        let initial_cap = proc.fifo_capacity();
        assert_eq!(initial_cap, FIFO_INIT_CAP);

        // Pre-generate 2 reusable 10 ms stereo blocks (noise + voice) so benchmark
        // measures pure DSP time, not synthetic wave generation.
        let voice_block = synth_speech_stereo(0, RNN_FRAME, 0.4);
        let mut rng = 0xCAFE_BABEu32;
        let noise_block: Vec<f32> = (0..RNN_FRAME)
            .flat_map(|_| {
                let s = 0.02 * next_noise(&mut rng);
                [s, s]
            })
            .collect();

        let mut out_buf = Vec::with_capacity(STEREO_BLOCK * 2);

        #[cfg(windows)]
        let cpu0 = thread_cpu_seconds();
        let t0 = Instant::now();
        // 60 seconds = 6,000 blocks of 10 ms @ 48 kHz stereo.
        for blk in 0..6_000 {
            out_buf.clear();
            let src = if (blk / 100) % 2 == 0 {
                &voice_block
            } else {
                &noise_block
            };
            proc.process_stereo(src, &shared, &mut out_buf);
            assert_eq!(out_buf.len(), STEREO_BLOCK);
        }
        let elapsed = t0.elapsed();
        #[cfg(windows)]
        let cpu_secs = (thread_cpu_seconds() - cpu0).max(0.0);
        #[cfg(not(windows))]
        let cpu_secs = elapsed.as_secs_f64();

        assert_eq!(
            proc.fifo_capacity(),
            initial_cap,
            "raw_fifo must never reallocate beyond initial capacity ({initial_cap})"
        );
        // Assert actual processing CPU time < 1.5s (immune to parallel video-transcode
        // test contention on Windows) and bounded wall-clock time.
        assert!(
            cpu_secs < 1.5,
            "60 s of 48 kHz stereo denoise used {cpu_secs:.3}s CPU time (wall {:.3}s, limit < 1.5s)",
            elapsed.as_secs_f64()
        );
        assert!(
            elapsed.as_secs_f64() < 6.0,
            "60 s of 48 kHz stereo denoise took {:.3}s wall time (limit < 6.0s under parallel test load)",
            elapsed.as_secs_f64()
        );
        eprintln!(
            "[denoise benchmark] 60s @ 48kHz stereo (6000 x 10ms blocks): cpu={:.1} ms ({:.3}% of 1 core), wall={:.1} ms",
            cpu_secs * 1000.0,
            (cpu_secs / 60.0) * 100.0,
            elapsed.as_secs_f64() * 1000.0,
        );
    }

    #[test]
    fn auto_vad_gate_opens_on_speech_holds_across_gap_and_handles_true_stereo() {
        let shared = MicDenoiseShared::new(MicDenoiseConfig::default());
        let mut proc = MicDenoiseProcessor::new();
        let mut out_all = Vec::with_capacity(STEREO_BLOCK * 80);
        let mut cursor = 0usize;

        // 300 ms synthetic harmonic speech with slight L/R stereo phase offset (true stereo).
        for _ in 0..30 {
            let mut chunk = synth_speech_stereo(cursor, RNN_FRAME, 0.50);
            for i in 0..RNN_FRAME {
                chunk[i * 2 + 1] *= 0.85;
            }
            cursor += RNN_FRAME;
            proc.process_stereo(&chunk, &shared, &mut out_all);
        }

        assert!(
            proc.has_right_rnn_state(),
            "true-stereo input (L != R) must initialize right RNNoise state"
        );
        let snap = shared.snapshot_meter();
        assert!(
            snap.gate_open,
            "auto VAD gate must open on harmonic speech (vad={:.3}, in_db={:.1})",
            snap.vad_prob,
            snap.input_db
        );
        assert!(
            rms_of(&out_all[10 * STEREO_BLOCK..30 * STEREO_BLOCK]) > 0.02,
            "speech must pass cleanly through auto VAD + RNNoise"
        );

        // 80 ms gap stays open under 120 ms hold.
        let silence = vec![0.0_f32; STEREO_BLOCK];
        for blk in 0..8 {
            proc.process_stereo(&silence, &shared, &mut out_all);
            assert!(
                shared.snapshot_meter().gate_open,
                "auto VAD hold must bridge 80 ms inter-word gap (block {blk})"
            );
        }

        // Reset releases both L & R neural states and resets meter.
        proc.reset(&shared);
        assert!(!proc.has_rnn_state());
        assert!(!proc.has_right_rnn_state());
        assert!(!shared.snapshot_meter().active);
    }

    #[test]
    fn config_clamping_and_meter_reset() {
        let shared = MicDenoiseShared::new(MicDenoiseConfig {
            enabled: true,
            suppression_strength: 999,
            voice_gate: true,
            gate_auto: true,
            gate_sensitivity: 250,
            gate_threshold_db: -200,
            gate_hold_ms: 5,
            highpass_filter: true,
        });
        let loaded = shared.load_config();
        assert_eq!(loaded.suppression_strength, 100);
        assert_eq!(loaded.gate_sensitivity, 100);
        assert_eq!(loaded.gate_threshold_db, -70);
        assert_eq!(loaded.gate_hold_ms, 20);

        shared.store_config(MicDenoiseConfig {
            gate_threshold_db: 12,
            gate_hold_ms: 9999,
            ..loaded
        });
        let loaded2 = shared.load_config();
        assert_eq!(loaded2.gate_threshold_db, -10);
        assert_eq!(loaded2.gate_hold_ms, 500);

        shared.update_meter(true, true, -18.4, -22.6, 0.87, true);
        let snap = shared.snapshot_meter();
        assert!(snap.active);
        assert!(snap.denoise_active);
        assert!((snap.input_db - -18.4).abs() < 0.15);
        assert!((snap.output_db - -22.6).abs() < 0.15);
        assert!((snap.vad_prob - 0.87).abs() < 0.005);
        assert!(snap.gate_open);

        shared.reset_meter();
        let reset = shared.snapshot_meter();
        assert!(!reset.active);
        assert!(!reset.denoise_active);
        assert_eq!(reset.input_db, METER_FLOOR_DB);
        assert_eq!(reset.output_db, METER_FLOOR_DB);
        assert_eq!(reset.vad_prob, 0.0);
        assert!(!reset.gate_open);
    }
}
