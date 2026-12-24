//! KAGE capture engine.
//!
//! Pipeline (all GPU resident, zero CPU readback of pixel data):
//!
//! ```text
//!  IDXGIOutputDuplication ──► ID3D11Texture2D (B8G8R8A8)
//!            │
//!            ├─► ID3D11VideoProcessor  (BGRA -> NV12, scale, full/limited range)
//!            │
//!            └─► IMFTransform (hardware H.264/HEVC MFT: NVENC / AMF / QSV)
//!                        │
//!                        ├──► RollingRingBuffer (Arc<[u8]>)  ──► Alt+C flush -> .mp4
//!                        └──► DirectRecorder (sync_channel)  ──► Alt+R stream -> .mp4
//! ```

#![allow(clippy::too_many_arguments)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};

// Public data model (mirrored by `src/lib/types.ts`)

/// 100-nanosecond units: the native Media Foundation time base.
pub const HNS_PER_SECOND: i64 = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EncoderVendor {
    Nvenc,
    AmdAmf,
    IntelQsv,
    #[serde(rename = "apple-videotoolbox")]
    AppleVideoToolbox,
    MediaFoundationSoftware,
    Unavailable,
}

impl EncoderVendor {
    pub fn label(self) -> &'static str {
        match self {
            EncoderVendor::Nvenc => "NVIDIA NVENC",
            EncoderVendor::AmdAmf => "AMD AMF (VCE)",
            EncoderVendor::IntelQsv => "Intel Quick Sync",
            EncoderVendor::AppleVideoToolbox => "Apple VideoToolbox",
            EncoderVendor::MediaFoundationSoftware => "Media Foundation (software)",
            EncoderVendor::Unavailable => "Unavailable",
        }
    }

    #[cfg(all(windows, not(feature = "headless-sim")))]
    fn from_friendly_name(name: &str) -> Self {
        let n = name.to_ascii_lowercase();
        if n.contains("nvidia") || n.contains("nvenc") {
            EncoderVendor::Nvenc
        } else if n.contains("amd") || n.contains("amf") || n.contains("radeon") {
            EncoderVendor::AmdAmf
        } else if n.contains("intel") || n.contains("quick sync") || n.contains("qsv") {
            EncoderVendor::IntelQsv
        } else {
            EncoderVendor::MediaFoundationSoftware
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncoderInfo {
    pub vendor: EncoderVendor,
    pub friendly_name: String,
    pub codec: String,
    pub hardware: bool,
    pub adapter_name: String,
    pub dedicated_vram_mb: u64,
}

impl Default for EncoderInfo {
    fn default() -> Self {
        Self {
            vendor: EncoderVendor::Unavailable,
            friendly_name: "Not initialised".into(),
            codec: "H.264".into(),
            hardware: false,
            adapter_name: "-".into(),
            dedicated_vram_mb: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Codec {
    H264,
    Hevc,
}

impl Codec {
    pub fn as_str(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
        }
    }
}

/// Which GPU runs the video encoder. Capture always runs on the GPU that drives the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EncoderGpu {
    /// The discrete GPU when an integrated one drives the display and the PC is on mains power,
    /// otherwise the display GPU.
    #[default]
    Auto,
    Display,
    /// The discrete GPU, also on battery. Every frame is copied to it through system memory.
    Discrete,
    /// The display GPU, but through the same copy, to measure what the copy costs.
    #[cfg(feature = "gpu-test")]
    DisplayCopied,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecorderConfig {
    pub buffer_seconds: u32,
    pub target_fps: u32,
    /// 0 = native monitor resolution.
    pub width: u32,
    pub height: u32,
    /// Game Mode downscale ceiling (0 = native). Keeps aspect ratio.
    #[serde(default)]
    pub max_height: u32,
    /// Game Mode: speed-biased encoder tuning + normal thread priority.
    #[serde(default)]
    pub performance_mode: bool,
    pub bitrate_kbps: u32,
    pub codec: Codec,
    #[serde(default)]
    pub encoder_gpu: EncoderGpu,
    pub monitor_index: u32,
    pub capture_system_audio: bool,
    pub capture_microphone: bool,
    pub game_volume: u32,
    pub mic_volume: u32,
    pub mic_device_id: Option<String>,
    #[serde(default)]
    pub mic_denoise: crate::media::denoise::MicDenoiseConfig,
    #[serde(default)]
    pub audio_app_isolation: bool,
    #[serde(default)]
    pub audio_app_mode: crate::settings::AudioIsolationMode,
    #[serde(default)]
    pub audio_app_targets: Vec<String>,
    #[serde(default)]
    pub separate_audio_tracks: bool,
    pub output_dir: PathBuf,
    pub output_subfolder: Option<String>,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            buffer_seconds: 60,
            target_fps: 60,
            width: 0,
            height: 0,
            max_height: 0,
            performance_mode: false,
            bitrate_kbps: 12_000,
            codec: Codec::H264,
            encoder_gpu: EncoderGpu::Auto,
            monitor_index: 0,
            capture_system_audio: true,
            capture_microphone: false,
            game_volume: 100,
            mic_volume: 100,
            mic_device_id: None,
            mic_denoise: crate::media::denoise::MicDenoiseConfig::default(),
            audio_app_isolation: false,
            audio_app_mode: crate::settings::AudioIsolationMode::Include,
            audio_app_targets: Vec::new(),
            separate_audio_tracks: false,
            output_dir: default_output_dir(),
            output_subfolder: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EngineState {
    Idle,
    Starting,
    Buffering,
    Flushing,
    Recovering,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineStats {
    pub state: EngineState,
    pub encoder: EncoderInfo,
    pub width: u32,
    pub height: u32,
    pub target_fps: u32,
    pub bitrate_kbps: u32,
    pub performance_mode: bool,
    pub integrated_gpu: bool,
    pub encoder_gpu: EncoderGpu,
    /// GPU that drives the captured display. `encoder.adapter_name` is the GPU that encodes.
    pub display_adapter: String,
    pub display_vram_mb: u64,
    pub capture_fps: f32,
    pub buffer_seconds: u32,
    pub buffered_seconds: f32,
    pub ring_bytes: u64,
    pub ring_frames: u32,
    pub process_rss_bytes: u64,
    pub encode_ms_avg: f32,
    pub gpu_submit_ms_avg: f32,
    pub dropped_frames: u64,
    pub device_resets: u32,
    pub audio_system: bool,
    pub audio_mic: bool,
    pub audio_drift_ms: f32,
    pub audio_error: Option<String>,
    pub privacy_active: bool,
    pub ring_enabled: bool,
    pub uptime_seconds: u64,
    pub last_error: Option<String>,
    pub recording_active: bool,
    pub recording_seconds: f32,
    pub recording_bytes: u64,
    pub recording_path: Option<String>,
    #[serde(default)]
    pub mic_denoise_active: bool,
    #[serde(default)]
    pub mic_input_db: f32,
    #[serde(default)]
    pub mic_vad_prob: f32,
    #[serde(default)]
    pub mic_gate_open: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipWriteResult {
    pub path: String,
    pub file_name: String,
    pub duration_seconds: f32,
    pub size_bytes: u64,
    pub flush_ms: f32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub has_audio: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error("capture engine is not running")]
    NotRunning,
    #[error("capture engine is already running")]
    AlreadyRunning,
    #[error("no frames in the rolling buffer yet")]
    EmptyBuffer,
    #[error("no compatible hardware encoder found (need NVENC, AMD AMF or Intel QSV)")]
    NoEncoder,
    #[error("monitor index {0} does not exist")]
    NoSuchMonitor(u32),
    #[error("graphics device lost and could not be recreated: {0}")]
    DeviceLost(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("windows api error: {0}")]
    Win(String),
    #[error("{0}")]
    Other(String),
}

pub type RResult<T> = Result<T, RecorderError>;

impl From<std::io::Error> for RecorderError {
    fn from(e: std::io::Error) -> Self {
        RecorderError::Io(e.to_string())
    }
}

// Rolling ring buffer

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    AudioMic,
}

#[derive(Clone)]
pub struct EncodedPacket {
    pub track: TrackKind,
    pub data: Arc<[u8]>,
    pub pts_hns: i64,
    pub duration_hns: i64,
    pub keyframe: bool,
    pub generation: u32,
}

impl EncodedPacket {
    #[inline]
    fn heap_size(&self) -> usize {
        self.data.len() + std::mem::size_of::<EncodedPacket>()
    }
}

#[cfg(all(windows, not(feature = "headless-sim")))]
pub struct QpcClock {
    pub freq: i64,
    pub origin: i64,
}

#[cfg(all(windows, not(feature = "headless-sim")))]
impl Default for QpcClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(all(windows, not(feature = "headless-sim")))]
impl QpcClock {
    pub fn new() -> Self {
        let mut freq = 0i64;
        let mut now = 0i64;
        unsafe {
            let _ = windows::Win32::System::Performance::QueryPerformanceFrequency(&mut freq);
            let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut now);
        }
        Self {
            freq: if freq == 0 { 10_000_000 } else { freq },
            origin: now,
        }
    }

    pub fn to_hns(&self, qpc: i64) -> i64 {
        ((qpc - self.origin) as i128 * HNS_PER_SECOND as i128 / self.freq as i128) as i64
    }

    pub fn now_hns(&self) -> i64 {
        let mut now = 0i64;
        unsafe {
            let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut now);
        }
        self.to_hns(now)
    }
}

#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
pub struct QpcClock {
    pub origin_hns: i64,
}

#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
impl Default for QpcClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
impl QpcClock {
    pub fn new() -> Self {
        Self {
            origin_hns: super::macos_ffi::uptime_hns(),
        }
    }

    pub fn to_hns(&self, uptime_hns: i64) -> i64 {
        uptime_hns - self.origin_hns
    }

    pub fn now_hns(&self) -> i64 {
        self.to_hns(super::macos_ffi::uptime_hns())
    }
}

#[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
pub struct QpcClock {
    start: std::time::Instant,
}

#[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
impl QpcClock {
    pub fn new() -> Self {
        Self {
            start: std::time::Instant::now(),
        }
    }

    pub fn to_hns(&self, qpc: i64) -> i64 {
        qpc
    }

    pub fn now_hns(&self) -> i64 {
        (self.start.elapsed().as_nanos() / 100) as i64
    }
}

#[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
impl Default for QpcClock {
    fn default() -> Self {
        Self::new()
    }
}

/// Fixed-duration FIFO of encoded packets with GOP-aligned eviction.
pub struct RollingRingBuffer {
    video: VecDeque<EncodedPacket>,
    audio: VecDeque<EncodedPacket>,
    audio_mic: VecDeque<EncodedPacket>,
    window_hns: i64,
    hard_byte_cap: usize,
    bytes: usize,
}

impl RollingRingBuffer {
    pub fn new(window_seconds: u32, hard_byte_cap_mb: usize) -> Self {
        Self {
            // Bounded initial allocation so a 600s config does not immediately
            // reserve huge VecDeque backing buffers before frames arrive.
            video: VecDeque::with_capacity((window_seconds as usize * 30).min(4096)),
            audio: VecDeque::with_capacity((window_seconds as usize * 25).min(2048)),
            audio_mic: VecDeque::new(),
            window_hns: window_seconds as i64 * HNS_PER_SECOND,
            hard_byte_cap: hard_byte_cap_mb * 1024 * 1024,
            bytes: 0,
        }
    }

    pub fn set_window(&mut self, window_seconds: u32, bitrate_kbps: u32) {
        self.window_hns = window_seconds as i64 * HNS_PER_SECOND;
        self.hard_byte_cap = ring_cap_mb(window_seconds, bitrate_kbps) * 1024 * 1024;
        self.prune();
    }

    #[cfg(test)]
    fn hard_byte_cap(&self) -> usize {
        self.hard_byte_cap
    }

    #[cfg(test)]
    fn audio_packets(&self) -> usize {
        self.audio.len()
    }

    pub fn push(&mut self, pkt: EncodedPacket) {
        self.bytes += pkt.heap_size();
        match pkt.track {
            TrackKind::Video => self.video.push_back(pkt),
            TrackKind::Audio => self.audio.push_back(pkt),
            TrackKind::AudioMic => self.audio_mic.push_back(pkt),
        }
        self.prune();
    }

    pub fn push_batch(&mut self, batch: &mut Vec<EncodedPacket>) {
        if batch.is_empty() {
            return;
        }
        for pkt in batch.drain(..) {
            self.bytes += pkt.heap_size();
            match pkt.track {
                TrackKind::Video => self.video.push_back(pkt),
                TrackKind::Audio => self.audio.push_back(pkt),
                TrackKind::AudioMic => self.audio_mic.push_back(pkt),
            }
        }
        self.prune();
    }

    fn newest_pts(&self) -> i64 {
        self.video.back().map(|p| p.pts_hns).unwrap_or(0)
    }

    fn pop_audio(&mut self) -> bool {
        match self.audio.pop_front() {
            Some(p) => {
                self.bytes -= p.heap_size().min(self.bytes);
                true
            }
            None => false,
        }
    }

    fn pop_audio_mic(&mut self) -> bool {
        match self.audio_mic.pop_front() {
            Some(p) => {
                self.bytes -= p.heap_size().min(self.bytes);
                true
            }
            None => false,
        }
    }

    fn prune(&mut self) {
        let newest = self.newest_pts();
        let cutoff = newest - self.window_hns;

        loop {
            let over_time = self
                .video
                .front()
                .map(|p| p.pts_hns < cutoff)
                .unwrap_or(false);
            let over_bytes = self.bytes > self.hard_byte_cap;
            if !(over_time || over_bytes) || self.video.len() < 2 {
                break;
            }

            if let Some(front) = self.video.pop_front() {
                self.bytes -= front.heap_size().min(self.bytes);
            }
            while let Some(next) = self.video.front() {
                if next.keyframe {
                    break;
                }
                if let Some(p) = self.video.pop_front() {
                    self.bytes -= p.heap_size().min(self.bytes);
                }
            }
        }

        let audio_cutoff = match self.video.front() {
            Some(p) => p.pts_hns - HNS_PER_SECOND / 5,
            None => match self.audio.back().or_else(|| self.audio_mic.back()) {
                Some(p) => p.pts_hns - self.window_hns,
                None => i64::MIN,
            },
        };
        while let Some(front) = self.audio.front() {
            if front.pts_hns >= audio_cutoff {
                break;
            }
            if !self.pop_audio() {
                break;
            }
        }
        while let Some(front) = self.audio_mic.front() {
            if front.pts_hns >= audio_cutoff {
                break;
            }
            if !self.pop_audio_mic() {
                break;
            }
        }

        while self.bytes > self.hard_byte_cap {
            let popped_a = self.pop_audio();
            let popped_m = self.pop_audio_mic();
            if !popped_a && !popped_m {
                break;
            }
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn video_frames(&self) -> usize {
        self.video.len()
    }

    pub fn span_seconds(&self) -> f32 {
        match (self.video.front(), self.video.back()) {
            (Some(a), Some(b)) => ((b.pts_hns + b.duration_hns - a.pts_hns) as f64
                / HNS_PER_SECOND as f64) as f32,
            _ => 0.0,
        }
    }

    pub fn clear(&mut self) {
        self.video.clear();
        self.audio.clear();
        self.audio_mic.clear();
        self.bytes = 0;
    }

    pub fn clear_and_shrink(&mut self) {
        self.clear();
        self.video.shrink_to_fit();
        self.audio.shrink_to_fit();
        self.audio_mic.shrink_to_fit();
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn snapshot(&self, max_seconds: Option<f32>) -> (Vec<EncodedPacket>, Vec<EncodedPacket>) {
        let (video, audio, _) = self.snapshot_tracks(max_seconds);
        (video, audio)
    }

    pub fn snapshot_tracks(
        &self,
        max_seconds: Option<f32>,
    ) -> (Vec<EncodedPacket>, Vec<EncodedPacket>, Vec<EncodedPacket>) {
        let generation = self.video.back().map(|p| p.generation).unwrap_or(0);
        let newest = self.newest_pts();
        let lower_bound = match max_seconds {
            Some(s) => newest - (s as f64 * HNS_PER_SECOND as f64) as i64,
            None => i64::MIN,
        };

        let mut start_idx = 0usize;
        for (i, p) in self.video.iter().enumerate() {
            if p.generation == generation && p.keyframe && p.pts_hns >= lower_bound {
                start_idx = i;
                break;
            }
            if p.generation == generation && p.keyframe {
                start_idx = i;
            }
        }

        let video: Vec<EncodedPacket> = self
            .video
            .iter()
            .skip(start_idx)
            .filter(|p| p.generation == generation)
            .cloned()
            .collect();

        let audio_start = video.first().map(|p| p.pts_hns).unwrap_or(0);
        let audio: Vec<EncodedPacket> = self
            .audio
            .iter()
            .filter(|p| p.generation == generation && p.pts_hns + p.duration_hns >= audio_start)
            .cloned()
            .collect();
        let audio_mic: Vec<EncodedPacket> = self
            .audio_mic
            .iter()
            .filter(|p| p.generation == generation && p.pts_hns + p.duration_hns >= audio_start)
            .cloned()
            .collect();

        (video, audio, audio_mic)
    }
}

// Shared engine state

struct SharedState {
    running: AtomicBool,
    stop_requested: AtomicBool,
    pub(super) force_device_reset: AtomicBool,
    privacy_gate: Arc<AtomicBool>,
    ring_enabled: Arc<AtomicBool>,
    force_key_record: Arc<AtomicBool>,
    direct_tx: Arc<Mutex<Option<SyncSender<EncodedPacket>>>>,
    generation: Arc<AtomicU32>,
    dropped_frames: AtomicU64,
    device_resets: AtomicU32,
    frames_encoded: AtomicU64,
    encode_ns_total: AtomicU64,
    submit_ns_total: AtomicU64,
    started_at: Mutex<Option<Instant>>,
    state: RwLock<EngineState>,
    last_error: RwLock<Option<String>>,
    encoder: RwLock<EncoderInfo>,
    dimensions: RwLock<(u32, u32)>,
    capture_fps: RwLock<f32>,
    effective_target_fps: RwLock<u32>,
    effective_bitrate_kbps: RwLock<u32>,
    integrated_gpu: RwLock<bool>,
    display_adapter: RwLock<(String, u64)>,
    audio_drift_tenths_ms: Arc<AtomicI32>,
    ring: Arc<Mutex<RollingRingBuffer>>,
    recording_active: AtomicBool,
    recording_started_at: Mutex<Option<Instant>>,
    recording_bytes: Arc<AtomicU64>,
    recording_path: RwLock<Option<String>>,
}

impl SharedState {
    fn new(cfg: &RecorderConfig) -> Self {
        Self {
            running: AtomicBool::new(false),
            stop_requested: AtomicBool::new(false),
            force_device_reset: AtomicBool::new(false),
            privacy_gate: Arc::new(AtomicBool::new(false)),
            ring_enabled: Arc::new(AtomicBool::new(true)),
            force_key_record: Arc::new(AtomicBool::new(false)),
            direct_tx: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU32::new(1)),
            dropped_frames: AtomicU64::new(0),
            device_resets: AtomicU32::new(0),
            frames_encoded: AtomicU64::new(0),
            encode_ns_total: AtomicU64::new(0),
            submit_ns_total: AtomicU64::new(0),
            started_at: Mutex::new(None),
            state: RwLock::new(EngineState::Idle),
            last_error: RwLock::new(None),
            encoder: RwLock::new(EncoderInfo::default()),
            dimensions: RwLock::new((0, 0)),
            capture_fps: RwLock::new(0.0),
            effective_target_fps: RwLock::new(0),
            effective_bitrate_kbps: RwLock::new(0),
            integrated_gpu: RwLock::new(false),
            display_adapter: RwLock::new(("-".into(), 0)),
            audio_drift_tenths_ms: Arc::new(AtomicI32::new(0)),
            ring: Arc::new(Mutex::new(RollingRingBuffer::new(
                cfg.buffer_seconds,
                ring_cap_mb(cfg.buffer_seconds, cfg.bitrate_kbps),
            ))),
            recording_active: AtomicBool::new(false),
            recording_started_at: Mutex::new(None),
            recording_bytes: Arc::new(AtomicU64::new(0)),
            recording_path: RwLock::new(None),
        }
    }

    fn set_state(&self, s: EngineState) {
        *self.state.write() = s;
    }

    #[cfg_attr(feature = "headless-sim", allow(dead_code))]
    fn fail(&self, msg: impl Into<String>) {
        let msg = msg.into();
        log::error!("[kage::recorder] {msg}");
        *self.last_error.write() = Some(msg);
        self.set_state(EngineState::Error);
    }
}

fn ring_cap_mb(buffer_seconds: u32, bitrate_kbps: u32) -> usize {
    let nominal = (buffer_seconds as u64 * bitrate_kbps as u64) / 8 / 1024;
    ((nominal as f64 * 1.6) as usize).clamp(24, 1536)
}

/// Computes even encoder canvas dimensions (`(w, h)`) from the source capture
/// size, optional explicit override, and Game Mode `max_height` cap.
pub(crate) fn compute_canvas_dimensions(
    src_w: u32,
    src_h: u32,
    cfg_w: u32,
    cfg_h: u32,
    max_height: u32,
) -> (u32, u32) {
    let base_w = if cfg_w > 0 {
        cfg_w
    } else if src_w > 0 {
        src_w
    } else {
        1920
    };
    let base_h = if cfg_h > 0 {
        cfg_h
    } else if src_h > 0 {
        src_h
    } else {
        1080
    };
    let mut dst_w = (base_w & !1).max(16);
    let mut dst_h = (base_h & !1).max(16);

    if max_height > 0 && max_height < dst_h && cfg_w == 0 && cfg_h == 0 {
        let h = (max_height & !1).max(16);
        let scaled_w = ((base_w as u64 * h as u64 + base_h.max(1) as u64 / 2)
            / base_h.max(1) as u64) as u32;
        dst_w = ((scaled_w + 1) & !1).max(16);
        dst_h = h;
    }

    (dst_w, dst_h)
}

/// Computes an aspect-preserving `(left, top, right, bottom)` destination
/// rectangle inside `(dst_w, dst_h)` with even coordinates for NV12 chroma.
#[cfg_attr(any(not(windows), feature = "headless-sim"), allow(dead_code))]
pub(crate) fn compute_aspect_fit_rect(
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> (i32, i32, i32, i32) {
    if src_w == 0 || src_h == 0 || dst_w < 2 || dst_h < 2 {
        return (0, 0, dst_w as i32, dst_h as i32);
    }

    let lhs = src_w as u64 * dst_h as u64;
    let rhs = dst_w as u64 * src_h as u64;
    if lhs == rhs {
        return (0, 0, dst_w as i32, dst_h as i32);
    }

    if lhs < rhs {
        // Source is narrower/taller than canvas: fit height, pillarbox left/right.
        let raw_w = ((src_w as u64 * dst_h as u64) + (src_h as u64 / 2)) / src_h as u64;
        let fit_w = ((raw_w as u32 + 1) & !1).clamp(2, dst_w);
        let left = ((dst_w - fit_w) / 2) & !1;
        let right = (left + fit_w).min(dst_w);
        (left as i32, 0, right as i32, dst_h as i32)
    } else {
        // Source is wider/shorter than canvas: fit width, letterbox top/bottom.
        let raw_h = ((src_h as u64 * dst_w as u64) + (src_w as u64 / 2)) / src_w as u64;
        let fit_h = ((raw_h as u32 + 1) & !1).clamp(2, dst_h);
        let top = ((dst_h - fit_h) / 2) & !1;
        let bottom = (top + fit_h).min(dst_h);
        (0, top as i32, dst_w as i32, bottom as i32)
    }
}

pub fn is_integrated_gpu(adapter_name: &str, vram_mb: u64) -> bool {
    if vram_mb > 0 && vram_mb < 2048 {
        return true;
    }
    let n = adapter_name.to_ascii_lowercase();
    if n.contains("arc") && vram_mb >= 2048 {
        return false;
    }
    n.contains("intel")
        || n.contains("iris")
        || n.contains("uhd graphics")
        || n.contains("hd graphics")
        || (n.contains("radeon") && n.contains("graphics"))
}

/// Which GPU to try next for encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(any(not(windows), feature = "headless-sim"), allow(dead_code))]
pub(crate) enum EncoderRoute {
    Display,
    /// Index into the other GPUs, strongest first.
    Other(usize),
}

/// Order in which GPUs are tried for encoding. Every GPU comes before the CPU encoder.
/// `others_integrated` holds one entry per other GPU, discrete ones first.
#[cfg_attr(any(not(windows), feature = "headless-sim"), allow(dead_code))]
pub(crate) fn encoder_routes(
    choice: EncoderGpu,
    display_integrated: bool,
    others_integrated: &[bool],
    on_battery: bool,
) -> Vec<EncoderRoute> {
    let has_discrete = others_integrated.first() == Some(&false);
    let other_first = has_discrete
        && match choice {
            // On battery the discrete GPU would stay awake just for the replay buffer.
            EncoderGpu::Auto => display_integrated && !on_battery,
            EncoderGpu::Discrete => true,
            _ => false,
        };
    let mut routes: Vec<_> = (0..others_integrated.len()).map(EncoderRoute::Other).collect();
    routes.insert(usize::from(other_first), EncoderRoute::Display);
    routes
}

/// Half-second windows in a row that must lose frames before encoding returns to the display GPU.
#[cfg_attr(any(not(windows), feature = "headless-sim"), allow(dead_code))]
pub(crate) const OTHER_GPU_BAD_WINDOWS: u32 = 6;

/// Counts consecutive windows in which more than a tenth of the frames were lost.
#[cfg_attr(any(not(windows), feature = "headless-sim"), allow(dead_code))]
pub(crate) fn next_bad_windows(bad_windows: u32, lost: u64, encoded: u32) -> u32 {
    if lost * 10 > lost + u64::from(encoded) {
        bad_windows + 1
    } else {
        0
    }
}

#[cfg_attr(any(not(windows), feature = "headless-sim"), allow(dead_code))]
pub(crate) const FS_STALL_BACKOFF_INITIAL_MS: u64 = 2_500;
#[cfg_attr(any(not(windows), feature = "headless-sim"), allow(dead_code))]
pub(crate) const FS_STALL_BACKOFF_MAX_MS: u64 = 30_000;

/// Computes the next `fs_stalled` proactive duplication refresh interval (ms):
/// starts at 2.5 s and doubles on each consecutive fullscreen stall up to 30 s.
#[cfg_attr(any(not(windows), feature = "headless-sim"), allow(dead_code))]
pub(crate) fn next_fs_stall_backoff_ms(current_ms: u64) -> u64 {
    current_ms
        .max(FS_STALL_BACKOFF_INITIAL_MS)
        .saturating_mul(2)
        .min(FS_STALL_BACKOFF_MAX_MS)
}

pub fn default_output_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return PathBuf::from(profile).join("Videos").join("KAGE");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Movies").join("KAGE");
        }
    }
    std::env::temp_dir().join("KAGE")
}

/// Returns free disk space (bytes) available to the calling user at `path`.
pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    {
        super::macos_ffi::free_disk_bytes(path)
    }
    #[cfg(not(all(target_os = "macos", not(feature = "headless-sim"))))]
    {
        platform::free_disk_bytes(path)
    }
}

// Direct streaming MP4 session (Alt + R)

struct DirectSession {
    path: PathBuf,
    file_name: String,
    subfolder: Option<String>,
    header: VideoFormatHeader,
    started_for_direct_only: bool,
    writer_handle: std::thread::JoinHandle<RResult<(f32, u64, bool)>>,
}

// CaptureEngine

pub struct CaptureEngine {
    shared: Arc<SharedState>,
    config: RwLock<RecorderConfig>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    audio: Mutex<Option<crate::media::audio::AudioCapture>>,
    audio_error: Arc<Mutex<Option<String>>>,
    game_gain: Arc<AtomicU32>,
    mic_gain: Arc<AtomicU32>,
    mic_device: Arc<parking_lot::RwLock<Option<String>>>,
    mic_denoise: Arc<crate::media::denoise::MicDenoiseShared>,
    mic_test: crate::media::audio::MicTestController,
    audio_isolation: Arc<parking_lot::RwLock<crate::media::audio::AudioIsolationConfig>>,
    video_format: Arc<Mutex<Option<VideoFormatHeader>>>,
    flush_lock: Mutex<()>,
    lifecycle: Mutex<()>,
    direct_session: Mutex<Option<DirectSession>>,
}

#[derive(Clone, Default)]
pub struct VideoFormatHeader {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub bitrate: u32,
    pub profile: u32,
    pub codec: u8, // 0 = H.264, 1 = HEVC
    pub sequence_header: Vec<u8>,
}

impl CaptureEngine {
    pub fn new() -> Self {
        let cfg = RecorderConfig::default();
        let mic_dev = cfg.mic_device_id.clone();
        let mic_denoise = Arc::new(crate::media::denoise::MicDenoiseShared::new(cfg.mic_denoise));
        let mic_test = crate::media::audio::MicTestController::new(cfg.mic_denoise);
        Self {
            shared: Arc::new(SharedState::new(&cfg)),
            config: RwLock::new(cfg),
            worker: Mutex::new(None),
            audio: Mutex::new(None),
            audio_error: Arc::new(Mutex::new(None)),
            game_gain: Arc::new(AtomicU32::new(1000)),
            mic_gain: Arc::new(AtomicU32::new(1000)),
            mic_device: Arc::new(parking_lot::RwLock::new(mic_dev)),
            mic_denoise,
            mic_test,
            audio_isolation: Arc::new(parking_lot::RwLock::new(
                crate::media::audio::AudioIsolationConfig::default(),
            )),
            video_format: Arc::new(Mutex::new(None)),
            flush_lock: Mutex::new(()),
            lifecycle: Mutex::new(()),
            direct_session: Mutex::new(None),
        }
    }

    pub fn config(&self) -> RecorderConfig {
        self.config.read().clone()
    }

    pub fn is_running(&self) -> bool {
        self.shared.running.load(Ordering::Acquire)
    }

    pub fn is_ring_enabled(&self) -> bool {
        self.shared.ring_enabled.load(Ordering::Acquire)
    }

    pub fn is_recording(&self) -> bool {
        self.shared.recording_active.load(Ordering::Acquire)
    }

    pub fn stats(&self) -> EngineStats {
        let cfg = self.config.read().clone();
        let (ring_bytes, ring_frames, buffered_seconds) = if self.is_ring_enabled() {
            let ring = self.shared.ring.lock();
            (
                ring.bytes() as u64,
                ring.video_frames() as u32,
                ring.span_seconds(),
            )
        } else {
            (0, 0, 0.0)
        };
        let frames = self.shared.frames_encoded.load(Ordering::Relaxed).max(1);
        let (w, h) = *self.shared.dimensions.read();

        let rec_active = self.shared.recording_active.load(Ordering::Acquire);
        let rec_seconds = if rec_active {
            self.shared
                .recording_started_at
                .lock()
                .map(|t| t.elapsed().as_secs_f32())
                .unwrap_or(0.0)
        } else {
            0.0
        };

        let mic_meter = self.mic_meter();
        let (display_adapter, display_vram_mb) = self.shared.display_adapter.read().clone();

        EngineStats {
            state: *self.shared.state.read(),
            encoder: self.shared.encoder.read().clone(),
            width: w,
            height: h,
            target_fps: {
                let effective = *self.shared.effective_target_fps.read();
                if effective > 0 {
                    effective
                } else {
                    cfg.target_fps
                }
            },
            bitrate_kbps: {
                let effective = *self.shared.effective_bitrate_kbps.read();
                if effective > 0 {
                    effective
                } else {
                    cfg.bitrate_kbps
                }
            },
            performance_mode: cfg.performance_mode,
            integrated_gpu: *self.shared.integrated_gpu.read(),
            encoder_gpu: cfg.encoder_gpu,
            display_adapter,
            display_vram_mb,
            capture_fps: *self.shared.capture_fps.read(),
            buffer_seconds: cfg.buffer_seconds,
            buffered_seconds,
            ring_bytes,
            ring_frames,
            process_rss_bytes: process_rss_bytes(),
            encode_ms_avg: (self.shared.encode_ns_total.load(Ordering::Relaxed) as f64
                / frames as f64
                / 1.0e6) as f32,
            gpu_submit_ms_avg: (self.shared.submit_ns_total.load(Ordering::Relaxed) as f64
                / frames as f64
                / 1.0e6) as f32,
            dropped_frames: self.shared.dropped_frames.load(Ordering::Relaxed),
            device_resets: self.shared.device_resets.load(Ordering::Relaxed),
            audio_system: cfg.capture_system_audio,
            audio_mic: cfg.capture_microphone,
            audio_drift_ms: self.shared.audio_drift_tenths_ms.load(Ordering::Relaxed) as f32 / 10.0,
            audio_error: self.audio_error.lock().clone(),
            privacy_active: self.shared.privacy_gate.load(Ordering::Acquire),
            ring_enabled: self.is_ring_enabled(),
            uptime_seconds: self
                .shared
                .started_at
                .lock()
                .map(|t| t.elapsed().as_secs())
                .unwrap_or(0),
            last_error: self.shared.last_error.read().clone(),
            recording_active: rec_active,
            recording_seconds: rec_seconds,
            recording_bytes: self.shared.recording_bytes.load(Ordering::Relaxed),
            recording_path: self.shared.recording_path.read().clone(),
            mic_denoise_active: mic_meter.denoise_active,
            mic_input_db: mic_meter.input_db,
            mic_vad_prob: mic_meter.vad_prob,
            mic_gate_open: mic_meter.gate_open,
        }
    }

    pub fn start(&self, cfg: RecorderConfig) -> RResult<EngineStats> {
        let _lc = self.lifecycle.lock();
        if self.is_running() {
            // If engine is running strictly for direct recording (Alt+R) and user
            // arms the replay buffer, enable the ring live without restarting!
            if !self.is_ring_enabled() {
                {
                    let mut ring = self.shared.ring.lock();
                    *ring = RollingRingBuffer::new(
                        cfg.buffer_seconds,
                        ring_cap_mb(cfg.buffer_seconds, cfg.bitrate_kbps),
                    );
                }
                self.shared.ring_enabled.store(true, Ordering::Release);
                if let Some(sess) = self.direct_session.lock().as_mut() {
                    sess.started_for_direct_only = false;
                }
                return Ok(self.stats());
            }
            return Err(RecorderError::AlreadyRunning);
        }
        self.start_with_mode_locked(cfg, true)
    }

    fn start_with_mode_locked(
        &self,
        cfg: RecorderConfig,
        enable_ring: bool,
    ) -> RResult<EngineStats> {
        if self.is_running() {
            return Err(RecorderError::AlreadyRunning);
        }
        std::fs::create_dir_all(&cfg.output_dir)?;

        self.shared
            .ring_enabled
            .store(enable_ring, Ordering::Release);
        {
            let mut ring = self.shared.ring.lock();
            if enable_ring {
                *ring = RollingRingBuffer::new(
                    cfg.buffer_seconds,
                    ring_cap_mb(cfg.buffer_seconds, cfg.bitrate_kbps),
                );
            } else {
                ring.clear_and_shrink();
            }
        }
        *self.video_format.lock() = None;
        *self.config.write() = cfg.clone();
        *self.shared.last_error.write() = None;
        self.shared.stop_requested.store(false, Ordering::Release);
        self.shared.running.store(true, Ordering::Release);
        self.shared.frames_encoded.store(0, Ordering::Relaxed);
        self.shared.encode_ns_total.store(0, Ordering::Relaxed);
        self.shared.submit_ns_total.store(0, Ordering::Relaxed);
        self.shared.dropped_frames.store(0, Ordering::Relaxed);
        self.shared.audio_drift_tenths_ms.store(0, Ordering::Relaxed);
        *self.shared.effective_target_fps.write() = cfg.target_fps;
        *self.shared.effective_bitrate_kbps.write() = cfg.bitrate_kbps;
        *self.shared.integrated_gpu.write() = false;
        *self.shared.started_at.lock() = Some(Instant::now());
        self.shared.set_state(EngineState::Starting);

        let clock = Arc::new(QpcClock::new());
        self.mic_denoise.store_config(cfg.mic_denoise);
        self.mic_test.set_denoise_config(cfg.mic_denoise);
        if !cfg.capture_microphone {
            self.mic_denoise.reset_meter();
        }

        if cfg.capture_system_audio || cfg.capture_microphone {
            *self.audio_error.lock() = None;
            self.game_gain
                .store(cfg.game_volume.min(100) * 10, Ordering::Release);
            self.mic_gain
                .store(cfg.mic_volume.min(100) * 10, Ordering::Release);
            *self.mic_device.write() = cfg.mic_device_id.clone();
            {
                let mut iso = self.audio_isolation.write();
                iso.enabled = cfg.audio_app_isolation;
                iso.mode = cfg.audio_app_mode;
                iso.targets = crate::media::audio::AudioIsolationConfig::normalized_targets(
                    &cfg.audio_app_targets,
                );
                iso.revision = iso.revision.wrapping_add(1);
            }
            match crate::media::audio::AudioCapture::start(
                cfg.capture_system_audio,
                cfg.capture_microphone,
                cfg.separate_audio_tracks,
                Arc::clone(&self.game_gain),
                Arc::clone(&self.mic_gain),
                Arc::clone(&self.mic_device),
                Arc::clone(&self.mic_denoise),
                Arc::clone(&self.audio_isolation),
                Arc::clone(&self.shared.ring),
                Arc::clone(&self.shared.ring_enabled),
                Arc::clone(&self.shared.direct_tx),
                Arc::clone(&self.shared.generation),
                Arc::clone(&self.audio_error),
                Arc::clone(&self.shared.audio_drift_tenths_ms),
                Arc::clone(&clock),
                cfg.performance_mode,
                Arc::clone(&self.shared.privacy_gate),
                self.mic_test.active_flag(),
            ) {
                Ok(a) => *self.audio.lock() = Some(a),
                Err(e) => {
                    *self.audio_error.lock() = Some(format!("audio thread could not start: {e}"));
                    log::warn!("[kage::audio] disabled: {e}");
                }
            }
        } else {
            *self.audio_error.lock() = None;
        }

        let shared = Arc::clone(&self.shared);
        let fmt = Arc::clone(&self.video_format);
        let thread_cfg = cfg.clone();
        let clock_c = Arc::clone(&clock);
        let handle = match std::thread::Builder::new()
            .name("kage-capture".into())
            .spawn(move || {
                set_thread_priority(thread_cfg.performance_mode);
                capture_thread_main(shared, thread_cfg, fmt, clock_c);
            }) {
            Ok(h) => h,
            Err(e) => {
                if let Some(a) = self.audio.lock().take() {
                    a.stop();
                }
                self.shared.running.store(false, Ordering::Release);
                self.shared.ring_enabled.store(false, Ordering::Release);
                self.shared.set_state(EngineState::Idle);
                return Err(RecorderError::Other(format!(
                    "failed to spawn capture thread: {e}"
                )));
            }
        };
        *self.worker.lock() = Some(handle);

        let deadline = Instant::now() + Duration::from_millis(2_000);
        while Instant::now() < deadline {
            if matches!(*self.shared.state.read(), EngineState::Buffering)
                && self.video_format.lock().is_some()
            {
                break;
            }
            if matches!(*self.shared.state.read(), EngineState::Error) {
                let msg = self
                    .shared
                    .last_error
                    .read()
                    .clone()
                    .unwrap_or_else(|| "unknown capture failure".into());
                self.stop_locked();
                return Err(RecorderError::Other(msg));
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        Ok(self.stats())
    }

    /// Disarms the replay buffer. If direct recording (`Alt + R`) is active,
    /// clears the ring and switches to Direct-Only mode instead of aborting the
    /// active recording; when `stop_recording` finishes, the engine stops cleanly.
    pub fn disarm_buffer(&self) {
        let _lc = self.lifecycle.lock();
        if self.is_recording() {
            self.shared.ring_enabled.store(false, Ordering::Release);
            self.shared.ring.lock().clear_and_shrink();
            if let Some(sess) = self.direct_session.lock().as_mut() {
                sess.started_for_direct_only = true;
            }
            return;
        }
        self.stop_locked();
    }

    pub fn stop(&self) {
        let _lc = self.lifecycle.lock();
        self.stop_locked();
    }

    fn stop_locked(&self) {
        // Finalize any active Alt+R MP4 stream first so the file is never left corrupt.
        if self.is_recording() {
            let _ = self.stop_recording_locked();
        }
        self.stop_engine_only();
    }

    /// Starts direct-to-disk MP4 streaming (`Alt + R`).
    ///
    /// Shares the GPU hardware encoder if the Replay Buffer is already armed,
    /// or boots capture in Direct-Only mode (0 MB ring RAM) if idle.
    pub fn start_recording(
        &self,
        cfg_when_idle: RecorderConfig,
        subfolder: Option<String>,
    ) -> RResult<String> {
        let _lc = self.lifecycle.lock();
        if self.is_recording() {
            return Err(RecorderError::Other("Direct recording already active".into()));
        }

        let cfg_eff = if self.is_running() {
            self.config.read().clone()
        } else {
            cfg_when_idle.clone()
        };
        let include_audio = cfg_eff.capture_system_audio || cfg_eff.capture_microphone;
        let include_audio_mic = cfg_eff.separate_audio_tracks
            && cfg_eff.capture_system_audio
            && cfg_eff.capture_microphone;
        let out_dir = match &subfolder {
            Some(sub) => cfg_eff.output_dir.join(sub),
            None => cfg_eff.output_dir.clone(),
        };
        std::fs::create_dir_all(&out_dir)?;

        if let Some(free) = free_disk_bytes(&out_dir) {
            const MIN_REC_BYTES: u64 = 250 * 1024 * 1024;
            if free < MIN_REC_BYTES {
                return Err(RecorderError::Other(format!(
                    "Not enough free disk space ({:.1} MB left, need at least 250 MB to start recording).",
                    free as f64 / 1_048_576.0
                )));
            }
        }

        let started_for_direct_only = if !self.is_running() {
            self.start_with_mode_locked(cfg_when_idle, false)?;
            true
        } else {
            false
        };

        let header = self.video_format.lock().clone().ok_or_else(|| {
            if started_for_direct_only {
                self.stop_locked();
            }
            RecorderError::Other("encoder header not ready yet".into())
        })?;

        let stem = format!(
            "KAGE_Rec_{}",
            chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")
        );
        let path = Self::unique_clip_path(&out_dir, &stem);
        let file_name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("{stem}.mp4"));

        let (tx, rx) = mpsc::sync_channel::<EncodedPacket>(256);
        let rec_bytes = Arc::clone(&self.shared.recording_bytes);
        rec_bytes.store(0, Ordering::Release);

        let writer_path = path.clone();
        let writer_header = header.clone();
        let writer_shared = Arc::clone(&self.shared);
        let writer_handle = std::thread::Builder::new()
            .name("kage-rec-writer".into())
            .spawn(move || {
                platform::run_direct_writer(
                    &writer_path,
                    &writer_header,
                    rx,
                    rec_bytes,
                    include_audio,
                    include_audio_mic,
                    writer_shared,
                )
            })
            .map_err(|e| {
                if started_for_direct_only {
                    self.stop_locked();
                }
                RecorderError::Other(format!("failed to spawn recording writer: {e}"))
            })?;

        // Arm keyframe request and install channel sink so the very next video
        // frame starts a clean IDR GOP in the recorded file.
        self.shared.force_key_record.store(true, Ordering::Release);
        *self.shared.direct_tx.lock() = Some(tx);

        let path_str = path.to_string_lossy().to_string();
        self.shared.recording_active.store(true, Ordering::Release);
        *self.shared.recording_started_at.lock() = Some(Instant::now());
        *self.shared.recording_path.write() = Some(path_str.clone());

        *self.direct_session.lock() = Some(DirectSession {
            path,
            file_name,
            subfolder,
            header,
            started_for_direct_only,
            writer_handle,
        });

        Ok(path_str)
    }

    /// Stops active direct-to-disk MP4 recording (`Alt + R`) and finalizes the file.
    pub fn stop_recording(&self) -> RResult<(ClipWriteResult, Option<String>)> {
        let _lc = self.lifecycle.lock();
        self.stop_recording_locked()
    }

    fn stop_recording_locked(&self) -> RResult<(ClipWriteResult, Option<String>)> {
        let sess = self
            .direct_session
            .lock()
            .take()
            .ok_or_else(|| RecorderError::Other("no active recording".into()))?;

        let t0 = Instant::now();
        // Dropping the SyncSender closes the channel so the writer thread drains
        // any remaining queued packets and calls IMFSinkWriter::Finalize().
        *self.shared.direct_tx.lock() = None;

        self.shared.recording_active.store(false, Ordering::Release);
        *self.shared.recording_started_at.lock() = None;
        *self.shared.recording_path.write() = None;

        let join_res = sess
            .writer_handle
            .join()
            .map_err(|_| RecorderError::Other("recording writer thread panicked".into()))?;

        if sess.started_for_direct_only {
            self.stop_engine_only();
        }

        let (duration_seconds, size_bytes, has_audio) = match join_res {
            Ok(v) => v,
            Err(e) => {
                let on_disk = std::fs::metadata(&sess.path).map(|m| m.len()).unwrap_or(0);
                if on_disk == 0 {
                    let _ = std::fs::remove_file(&sess.path);
                }
                return Err(e);
            }
        };

        self.shared.recording_bytes.store(0, Ordering::Release);

        Ok((
            ClipWriteResult {
                path: sess.path.to_string_lossy().to_string(),
                file_name: sess.file_name,
                duration_seconds,
                size_bytes,
                flush_ms: t0.elapsed().as_secs_f32() * 1000.0,
                width: sess.header.width,
                height: sess.header.height,
                fps: sess.header.fps_num.max(1),
                has_audio,
            },
            sess.subfolder,
        ))
    }

    fn stop_engine_only(&self) {
        self.shared.stop_requested.store(true, Ordering::Release);
        if let Some(a) = self.audio.lock().take() {
            a.stop();
        }
        if let Some(h) = self.worker.lock().take() {
            let _ = h.join();
        }
        self.shared.running.store(false, Ordering::Release);
        self.shared.ring_enabled.store(false, Ordering::Release);
        self.shared.set_state(EngineState::Idle);
        self.shared.ring.lock().clear_and_shrink();
        self.mic_denoise.reset_meter();
        *self.shared.effective_target_fps.write() = 0;
        *self.shared.effective_bitrate_kbps.write() = 0;
        *self.shared.integrated_gpu.write() = false;
        *self.shared.capture_fps.write() = 0.0;
    }

    pub fn set_buffer_seconds(&self, seconds: u32) {
        let seconds = seconds.clamp(5, 600);
        let bitrate = {
            let mut cfg = self.config.write();
            cfg.buffer_seconds = seconds;
            cfg.bitrate_kbps
        };
        self.shared.ring.lock().set_window(seconds, bitrate);
    }

    pub fn set_output_dir(&self, dir: PathBuf) {
        self.config.write().output_dir = dir;
    }

    pub fn set_output_subfolder(&self, sub: Option<String>) {
        self.config.write().output_subfolder = sub;
    }

    pub fn set_privacy_gate(&self, gate: bool) {
        self.shared.privacy_gate.store(gate, Ordering::Release);
        if gate {
            self.shared.ring.lock().clear();
        }
    }

    pub fn set_audio_volumes(&self, game: u32, mic: u32) {
        self.game_gain.store(game.min(100) * 10, Ordering::Release);
        self.mic_gain.store(mic.min(100) * 10, Ordering::Release);
        self.mic_test.touch_if_active();
    }

    pub fn set_mic_test_volume(&self, mic_volume: u32) {
        self.mic_test.set_volume(mic_volume);
    }

    pub fn set_mic_device(&self, device_id: Option<String>) {
        *self.mic_device.write() = device_id;
        self.mic_test.touch_if_active();
    }

    pub fn set_mic_denoise(&self, cfg: crate::media::denoise::MicDenoiseConfig) {
        let clamped = cfg.clamped();
        self.config.write().mic_denoise = clamped;
        self.mic_denoise.store_config(clamped);
        self.mic_test.set_denoise_config(clamped);
        self.mic_test.touch_if_active();
    }

    pub fn set_mic_test_mode(
        &self,
        mode: crate::media::denoise::MicTestMode,
        mic_volume: u32,
    ) -> Result<crate::media::denoise::MicMeterSnapshot, String> {
        self.mic_test
            .set_mode(mode, mic_volume, Arc::clone(&self.mic_device))?;
        Ok(self.mic_meter())
    }

    pub fn stop_mic_test(&self) {
        self.mic_test.stop();
    }

    pub fn mic_meter(&self) -> crate::media::denoise::MicMeterSnapshot {
        if let Some(snap) = self.mic_test.snapshot_if_active() {
            return snap;
        }
        let mut snap = self.mic_denoise.snapshot_meter();
        snap.test_active = false;
        snap.test_mode = crate::media::denoise::MicTestMode::Off;
        snap.test_error = self.mic_test.last_error();
        snap
    }

    pub fn set_audio_isolation(
        &self,
        enabled: bool,
        mode: crate::settings::AudioIsolationMode,
        targets: Vec<String>,
    ) {
        let normalized = crate::media::audio::AudioIsolationConfig::normalized_targets(&targets);
        {
            let mut cfg = self.config.write();
            cfg.audio_app_isolation = enabled;
            cfg.audio_app_mode = mode;
            cfg.audio_app_targets = normalized.clone();
        }
        let mut iso = self.audio_isolation.write();
        iso.enabled = enabled;
        iso.mode = mode;
        iso.targets = normalized;
        iso.revision = iso.revision.wrapping_add(1);
    }

    pub fn simulate_device_loss(&self) {
        self.shared.force_device_reset.store(true, Ordering::Release);
    }

    fn unique_clip_path(out_dir: &Path, stem: &str) -> PathBuf {
        let mut candidate = out_dir.join(format!("{stem}.mp4"));
        let mut n = 2u32;
        while candidate.exists() {
            candidate = out_dir.join(format!("{stem}_{n}.mp4"));
            n += 1;
        }
        candidate
    }

    pub fn flush_to_disk(&self, max_seconds: Option<f32>) -> RResult<ClipWriteResult> {
        let _guard = match self.flush_lock.try_lock() {
            Some(g) => g,
            None => {
                return Err(RecorderError::Other(
                    "Save replay already in progress".into(),
                ))
            }
        };
        self.flush_to_disk_inner(max_seconds)
    }

    fn flush_to_disk_inner(&self, max_seconds: Option<f32>) -> RResult<ClipWriteResult> {
        if !self.is_running() || !self.is_ring_enabled() {
            return Err(RecorderError::NotRunning);
        }
        let t0 = Instant::now();
        let cfg = self.config.read().clone();

        let (video, audio, audio_mic) = {
            let ring = self.shared.ring.lock();
            if ring.video_frames() == 0 {
                return Err(RecorderError::EmptyBuffer);
            }
            ring.snapshot_tracks(max_seconds)
        };

        let est_bytes: u64 = video
            .iter()
            .chain(audio.iter())
            .chain(audio_mic.iter())
            .map(|p| p.data.len() as u64)
            .sum();
        let out_dir = match &cfg.output_subfolder {
            Some(sub) => cfg.output_dir.join(sub),
            None => cfg.output_dir.clone(),
        };
        std::fs::create_dir_all(&out_dir)?;

        if let Some(free) = free_disk_bytes(&out_dir) {
            let needed = est_bytes + 16 * 1024 * 1024;
            if free < needed {
                return Err(RecorderError::Other(format!(
                    "Low disk space ({:.1} MB free, need ~{:.1} MB). Free space or choose another folder.",
                    free as f64 / 1_048_576.0,
                    needed as f64 / 1_048_576.0
                )));
            }
        }

        let header = self
            .video_format
            .lock()
            .clone()
            .ok_or_else(|| RecorderError::Other("encoder header not ready yet".into()))?;

        let prev_state = *self.shared.state.read();
        self.shared.set_state(EngineState::Flushing);

        let written = (|| -> RResult<(PathBuf, String)> {
            let stem = format!(
                "KAGE_Replay_{}",
                chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")
            );
            let path = Self::unique_clip_path(&out_dir, &stem);
            let file_name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("{stem}.mp4"));

            if let Err(e) = mux_packets_to_mp4(&path, &header, &video, &audio, &audio_mic) {
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
            Ok((path, file_name))
        })();

        self.shared.set_state(prev_state);

        let (path, file_name) = written?;
        let duration_hns = match (video.first(), video.last()) {
            (Some(a), Some(b)) => (b.pts_hns + b.duration_hns - a.pts_hns).max(0),
            _ => 0,
        };
        let has_audio = !audio.is_empty() || !audio_mic.is_empty();
        let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);

        Ok(ClipWriteResult {
            path: path.to_string_lossy().to_string(),
            file_name,
            duration_seconds: duration_hns as f32 / HNS_PER_SECOND as f32,
            size_bytes,
            flush_ms: t0.elapsed().as_secs_f32() * 1000.0,
            width: header.width,
            height: header.height,
            fps: header.fps_num.max(1),
            has_audio,
        })
    }
}

impl Default for CaptureEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CaptureEngine {
    fn drop(&mut self) {
        self.stop_mic_test();
        if self.is_running() || self.is_recording() {
            self.stop();
        }
    }
}

// Windows capture & sink writer implementation

#[cfg(all(windows, not(feature = "headless-sim")))]
mod win {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{Interface, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{
        E_ACCESSDENIED, E_UNEXPECTED, FALSE, HMODULE, LUID, RECT, TRUE,
    };
    use windows::Win32::Graphics::Direct3D::{
        D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    };
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS,
    };
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
        THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};

    /// Like `hr`, but says which step failed.
    fn at(step: &'static str) -> impl FnOnce(windows::core::Error) -> RecorderError {
        move |e| RecorderError::Win(format!("{step}: {e}"))
    }

    pub(super) fn hr(e: windows::core::Error) -> RecorderError {
        RecorderError::Win(format!("{} (0x{:08X})", e.message(), e.code().0 as u32))
    }

    pub(super) fn is_device_fatal(code: windows::core::HRESULT) -> bool {
        code == DXGI_ERROR_DEVICE_REMOVED
            || code == DXGI_ERROR_DEVICE_RESET
            || code == DXGI_ERROR_DEVICE_HUNG
            || code == DXGI_ERROR_DRIVER_INTERNAL_ERROR
    }

    pub(super) fn is_duplication_lost(code: windows::core::HRESULT) -> bool {
        code == DXGI_ERROR_ACCESS_LOST
            || code == DXGI_ERROR_INVALID_CALL
            || code == DXGI_ERROR_SESSION_DISCONNECTED
            || code == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE
            || code == E_ACCESSDENIED
            || code == E_UNEXPECTED
    }

    pub(super) fn query_display_mode(device_name: &[u16; 32]) -> Option<(u32, u32, u32)> {
        unsafe {
            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if EnumDisplaySettingsW(PCWSTR(device_name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm)
                .as_bool()
                && dm.dmPelsWidth > 0
                && dm.dmPelsHeight > 0
            {
                Some((
                    dm.dmPelsWidth,
                    dm.dmPelsHeight,
                    dm.Anonymous1.Anonymous2.dmDisplayOrientation.0,
                ))
            } else {
                None
            }
        }
    }

    pub(super) fn current_fg_hwnd() -> isize {
        unsafe { GetForegroundWindow().0 as isize }
    }

    pub(super) fn is_foreground_fullscreen(monitor_rect: &RECT) -> bool {
        let mon_w = monitor_rect.right - monitor_rect.left;
        let mon_h = monitor_rect.bottom - monitor_rect.top;
        if mon_w <= 0 || mon_h <= 0 {
            return false;
        }
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_invalid() {
                return false;
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return false;
            }
            const TOL: i32 = 8;
            rect.left <= monitor_rect.left + TOL
                && rect.top <= monitor_rect.top + TOL
                && rect.right >= monitor_rect.right - TOL
                && rect.bottom >= monitor_rect.bottom - TOL
        }
    }

    pub(super) fn normalize_vp_input_format(fmt: DXGI_FORMAT) -> DXGI_FORMAT {
        if fmt == DXGI_FORMAT_UNKNOWN || fmt == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB {
            DXGI_FORMAT_B8G8R8A8_UNORM
        } else if fmt == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB {
            DXGI_FORMAT_R8G8B8A8_UNORM
        } else {
            fmt
        }
    }

    unsafe fn open_duplication(
        device: &ID3D11Device,
        output: &IDXGIOutput,
    ) -> windows::core::Result<IDXGIOutputDuplication> {
        if let Ok(output5) = output.cast::<IDXGIOutput5>() {
            let formats = [
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_FORMAT_R8G8B8A8_UNORM,
                DXGI_FORMAT_R10G10B10A2_UNORM,
                DXGI_FORMAT_R16G16B16A16_FLOAT,
            ];
            if let Ok(dupl) = output5.DuplicateOutput1(device, 0, &formats) {
                return Ok(dupl);
            }
        }
        let output1: IDXGIOutput1 = output.cast()?;
        output1.DuplicateOutput(device)
    }

    /// Displays that Desktop Duplication refuses because this process runs on another GPU.
    pub(super) fn count_refused_displays() -> u32 {
        let mut refused = 0;
        for gpu in list_gpus() {
            let Ok(gpu_device) = EncoderDevice::open(&gpu) else { continue };
            let mut idx = 0u32;
            while let Ok(output) = unsafe { gpu.adapter.EnumOutputs(idx) } {
                idx += 1;
                let result = unsafe { open_duplication(&gpu_device.device, &output) };
                if matches!(result, Err(e) if e.code() == DXGI_ERROR_UNSUPPORTED) {
                    refused += 1;
                }
            }
        }
        refused
    }

    fn resolve_dupl_dimensions(
        dupl: &IDXGIOutputDuplication,
        odesc: &DXGI_OUTPUT_DESC,
    ) -> (u32, u32, DXGI_FORMAT, DXGI_MODE_ROTATION, u32, u32, u32) {
        let desc = unsafe { dupl.GetDesc() };
        let gdi_mode = query_display_mode(&odesc.DeviceName);
        let rect_w = (odesc.DesktopCoordinates.right - odesc.DesktopCoordinates.left).max(0) as u32;
        let rect_h = (odesc.DesktopCoordinates.bottom - odesc.DesktopCoordinates.top).max(0) as u32;

        let mut src_w = desc.ModeDesc.Width;
        let mut src_h = desc.ModeDesc.Height;
        if src_w == 0 || src_h == 0 {
            if let Some((gw, gh, _)) = gdi_mode {
                src_w = gw;
                src_h = gh;
            } else {
                src_w = rect_w;
                src_h = rect_h;
            }
        }
        let (mode_w, mode_h, mode_ori) = gdi_mode.unwrap_or((src_w, src_h, 0));
        (
            src_w,
            src_h,
            normalize_vp_input_format(desc.ModeDesc.Format),
            desc.Rotation,
            mode_w,
            mode_h,
            mode_ori,
        )
    }

    pub(super) fn free_disk_bytes(path: &Path) -> Option<u64> {
        let mut check = path.to_path_buf();
        while !check.exists() {
            if !check.pop() {
                break;
            }
        }
        let wide: Vec<u16> = check
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free_to_caller = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_to_caller),
                None,
                None,
            )
        };
        if ok.is_ok() {
            Some(free_to_caller)
        } else {
            None
        }
    }

    pub(super) struct MfSession {
        com_owned: bool,
    }

    impl MfSession {
        pub fn new() -> RResult<Self> {
            unsafe {
                let com_owned = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
                if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) {
                    if com_owned {
                        CoUninitialize();
                    }
                    return Err(hr(e));
                }
                Ok(Self { com_owned })
            }
        }
    }

    impl Drop for MfSession {
        fn drop(&mut self) {
            unsafe {
                let _ = MFShutdown();
                if self.com_owned {
                    CoUninitialize();
                }
            }
        }
    }

    pub(super) struct HighResTimerGuard;

    impl HighResTimerGuard {
        pub fn new() -> Self {
            unsafe {
                let _ = timeBeginPeriod(1);
            }
            Self
        }
    }

    impl Drop for HighResTimerGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = timeEndPeriod(1);
            }
        }
    }

    pub(super) enum ReacquireOutcome {
        Reacquired,
        TransientRetry(String),
        NeedFullRebuild(String),
    }

    pub(super) struct GraphicsStack {
        pub factory: IDXGIFactory1,
        pub device: ID3D11Device,
        pub context: ID3D11DeviceContext,
        pub duplication: Option<IDXGIOutputDuplication>,
        pub adapter_luid: LUID,
        pub device_name: [u16; 32],
        pub monitor_rect: RECT,
        pub adapter_name: String,
        pub vram_mb: u64,
        pub src_width: u32,
        pub src_height: u32,
        pub src_format: DXGI_FORMAT,
        pub src_rotation: DXGI_MODE_ROTATION,
        pub mode_width: u32,
        pub mode_height: u32,
        pub mode_orientation: u32,
    }

    impl GraphicsStack {
        pub fn create(monitor_index: u32) -> RResult<Self> {
            unsafe {
                let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(hr)?;
                let mut flat = 0u32;
                let mut adapter_idx = 0u32;
                loop {
                    let adapter: IDXGIAdapter1 = match factory.EnumAdapters1(adapter_idx) {
                        Ok(a) => a,
                        Err(_) => break,
                    };
                    let adesc = adapter.GetDesc1().map_err(hr)?;
                    if (adesc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                        adapter_idx += 1;
                        continue;
                    }
                    let mut output_idx = 0u32;
                    loop {
                        let output: IDXGIOutput = match adapter.EnumOutputs(output_idx) {
                            Ok(o) => o,
                            Err(_) => break,
                        };
                        if flat == monitor_index {
                            return Self::build(factory, &adapter, &adesc, &output);
                        }
                        flat += 1;
                        output_idx += 1;
                    }
                    adapter_idx += 1;
                }
                Err(RecorderError::NoSuchMonitor(monitor_index))
            }
        }

        unsafe fn build(
            factory: IDXGIFactory1,
            adapter: &IDXGIAdapter1,
            adesc: &DXGI_ADAPTER_DESC1,
            output: &IDXGIOutput,
        ) -> RResult<Self> {
            let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let mut level = D3D_FEATURE_LEVEL::default();

            D3D11CreateDevice(
                adapter,
                windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut context),
            )
            .map_err(hr)?;

            let device = device.ok_or_else(|| RecorderError::Other("no d3d11 device".into()))?;
            let context = context.ok_or_else(|| RecorderError::Other("no d3d11 context".into()))?;

            let mt: ID3D11Multithread = device.cast().map_err(hr)?;
            let _ = mt.SetMultithreadProtected(TRUE);

            let odesc = output.GetDesc().map_err(hr)?;
            let duplication = open_duplication(&device, output).map_err(|e| {
                if e.code() == DXGI_ERROR_UNSUPPORTED {
                    RecorderError::Other(
                        "Windows runs KAGE on the wrong GPU. Restart KAGE. If this stays, set KAGE to Power saving in Windows Settings > System > Display > Graphics".into(),
                    )
                } else {
                    hr(e)
                }
            })?;

            let (src_width, src_height, src_format, src_rotation, mode_width, mode_height, mode_orientation) =
                resolve_dupl_dimensions(&duplication, &odesc);

            let adapter_name = String::from_utf16_lossy(
                &adesc.Description[..adesc
                    .Description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(adesc.Description.len())],
            );

            Ok(Self {
                factory,
                src_width,
                src_height,
                src_format,
                src_rotation,
                mode_width,
                mode_height,
                mode_orientation,
                adapter_luid: adesc.AdapterLuid,
                device_name: odesc.DeviceName,
                monitor_rect: odesc.DesktopCoordinates,
                device,
                context,
                duplication: Some(duplication),
                adapter_name,
                vram_mb: (adesc.DedicatedVideoMemory / (1024 * 1024)) as u64,
            })
        }

        /// Drops any existing `IDXGIOutputDuplication` and attempts to reacquire
        /// desktop duplication on the existing `ID3D11Device` so resolution / Alt+Tab
        /// switches preserve `HardwareEncoder`, replay ring generation, and active `Alt+R` streams.
        pub fn reacquire_duplication_same_device(&mut self, monitor_index: u32) -> ReacquireOutcome {
            self.duplication = None;
            unsafe {
                if let Err(e) = self.device.GetDeviceRemovedReason() {
                    return ReacquireOutcome::NeedFullRebuild(format!(
                        "device removed ({})",
                        hr(e)
                    ));
                }

                let factory: IDXGIFactory1 = match CreateDXGIFactory1() {
                    Ok(f) => f,
                    Err(e) => return ReacquireOutcome::TransientRetry(hr(e).to_string()),
                };

                let mut flat = 0u32;
                let mut adapter_idx = 0u32;
                let mut fallback_target: Option<(LUID, IDXGIOutput, DXGI_OUTPUT_DESC)> = None;
                let mut matched_target: Option<(LUID, IDXGIOutput, DXGI_OUTPUT_DESC)> = None;

                while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                    let Ok(adesc) = adapter.GetDesc1() else {
                        adapter_idx += 1;
                        continue;
                    };
                    if (adesc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                        adapter_idx += 1;
                        continue;
                    }
                    let mut output_idx = 0u32;
                    while let Ok(output) = adapter.EnumOutputs(output_idx) {
                        if let Ok(odesc) = output.GetDesc() {
                            if odesc.DeviceName == self.device_name {
                                matched_target = Some((adesc.AdapterLuid, output, odesc));
                                break;
                            }
                            if flat == monitor_index {
                                fallback_target = Some((adesc.AdapterLuid, output, odesc));
                            }
                        }
                        flat += 1;
                        output_idx += 1;
                    }
                    if matched_target.is_some() {
                        break;
                    }
                    adapter_idx += 1;
                }

                let Some((luid, output, odesc)) = matched_target.or(fallback_target) else {
                    return ReacquireOutcome::TransientRetry(format!(
                        "monitor {monitor_index} temporarily unavailable during mode switch"
                    ));
                };

                if (luid.LowPart, luid.HighPart)
                    != (self.adapter_luid.LowPart, self.adapter_luid.HighPart)
                {
                    return ReacquireOutcome::NeedFullRebuild(
                        "display moved to a different GPU adapter".into(),
                    );
                }

                match open_duplication(&self.device, &output) {
                    Ok(dupl) => {
                        let (
                            src_width,
                            src_height,
                            src_format,
                            src_rotation,
                            mode_width,
                            mode_height,
                            mode_orientation,
                        ) = resolve_dupl_dimensions(&dupl, &odesc);
                        self.factory = factory;
                        self.device_name = odesc.DeviceName;
                        self.monitor_rect = odesc.DesktopCoordinates;
                        self.src_width = src_width;
                        self.src_height = src_height;
                        self.src_format = src_format;
                        self.src_rotation = src_rotation;
                        self.mode_width = mode_width;
                        self.mode_height = mode_height;
                        self.mode_orientation = mode_orientation;
                        self.duplication = Some(dupl);
                        ReacquireOutcome::Reacquired
                    }
                    Err(e) => {
                        if is_device_fatal(e.code()) {
                            ReacquireOutcome::NeedFullRebuild(hr(e).to_string())
                        } else {
                            ReacquireOutcome::TransientRetry(hr(e).to_string())
                        }
                    }
                }
            }
        }

        pub fn reacquire_duplication(&mut self, monitor_index: u32) -> RResult<()> {
            self.duplication = None;
            let rebuilt = Self::create(monitor_index)?;
            *self = rebuilt;
            Ok(())
        }
    }

    #[allow(dead_code)]
    pub(super) struct ColorConverter {
        device: ID3D11Device,
        vdevice: ID3D11VideoDevice,
        vcontext: ID3D11VideoContext,
        context: ID3D11DeviceContext,
        processor: ID3D11VideoProcessor,
        enumerator: ID3D11VideoProcessorEnumerator,
        input_tex: ID3D11Texture2D,
        in_view: ID3D11VideoProcessorInputView,
        slots: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
        cur_slot: usize,
        src_w: u32,
        src_h: u32,
        src_format: DXGI_FORMAT,
        src_rotation: DXGI_MODE_ROTATION,
        dst_w: u32,
        dst_h: u32,
        fps: u32,
        optimal_speed: bool,
    }

    impl ColorConverter {
        pub fn new(
            device: &ID3D11Device,
            context: &ID3D11DeviceContext,
            src_w: u32,
            src_h: u32,
            src_format: DXGI_FORMAT,
            src_rotation: DXGI_MODE_ROTATION,
            dst_w: u32,
            dst_h: u32,
            fps: u32,
            optimal_speed: bool,
        ) -> RResult<Self> {
            let src_w = src_w.max(2);
            let src_h = src_h.max(2);
            let src_format = normalize_vp_input_format(src_format);

            unsafe {
                let vdevice: ID3D11VideoDevice = device.cast().map_err(hr)?;
                let vcontext: ID3D11VideoContext = context.cast().map_err(hr)?;

                let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: DXGI_RATIONAL {
                        Numerator: fps,
                        Denominator: 1,
                    },
                    InputWidth: src_w,
                    InputHeight: src_h,
                    OutputFrameRate: DXGI_RATIONAL {
                        Numerator: fps,
                        Denominator: 1,
                    },
                    OutputWidth: dst_w,
                    OutputHeight: dst_h,
                    Usage: if optimal_speed {
                        D3D11_VIDEO_USAGE_OPTIMAL_SPEED
                    } else {
                        D3D11_VIDEO_USAGE_PLAYBACK_NORMAL
                    },
                };

                let enumerator = vdevice
                    .CreateVideoProcessorEnumerator(&content_desc)
                    .map_err(hr)?;
                let processor = vdevice.CreateVideoProcessor(&enumerator, 0).map_err(hr)?;

                let in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: 0x0000_0001,
                };
                let out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: 0x0000_0004,
                };
                vcontext.VideoProcessorSetStreamColorSpace(&processor, 0, &in_cs);
                vcontext.VideoProcessorSetOutputColorSpace(&processor, &out_cs);
                vcontext.VideoProcessorSetStreamFrameFormat(
                    &processor,
                    0,
                    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                );
                vcontext.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, FALSE);

                let vp_rot = match src_rotation {
                    DXGI_MODE_ROTATION_ROTATE90 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
                    DXGI_MODE_ROTATION_ROTATE180 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
                    DXGI_MODE_ROTATION_ROTATE270 => D3D11_VIDEO_PROCESSOR_ROTATION_270,
                    _ => D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
                };
                let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
                let supports_rot = enumerator.GetVideoProcessorCaps(&mut caps).is_ok()
                    && (caps.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0 as u32)
                        != 0;
                let (eff_w, eff_h) =
                    if vp_rot != D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY && supports_rot {
                        vcontext.VideoProcessorSetStreamRotation(&processor, 0, TRUE, vp_rot);
                        if matches!(
                            vp_rot,
                            D3D11_VIDEO_PROCESSOR_ROTATION_90 | D3D11_VIDEO_PROCESSOR_ROTATION_270
                        ) {
                            (src_h, src_w)
                        } else {
                            (src_w, src_h)
                        }
                    } else {
                        (src_w, src_h)
                    };

                let (dl, dt, dr, db) = compute_aspect_fit_rect(eff_w, eff_h, dst_w, dst_h);
                let src_rect = RECT {
                    left: 0,
                    top: 0,
                    right: src_w as i32,
                    bottom: src_h as i32,
                };
                let dst_rect = RECT {
                    left: dl,
                    top: dt,
                    right: dr,
                    bottom: db,
                };
                let target_rect = RECT {
                    left: 0,
                    top: 0,
                    right: dst_w as i32,
                    bottom: dst_h as i32,
                };
                let black_bg = D3D11_VIDEO_COLOR {
                    Anonymous: D3D11_VIDEO_COLOR_0 {
                        RGBA: D3D11_VIDEO_COLOR_RGBA {
                            R: 0.0,
                            G: 0.0,
                            B: 0.0,
                            A: 1.0,
                        },
                    },
                };
                vcontext.VideoProcessorSetStreamSourceRect(&processor, 0, TRUE, Some(&src_rect));
                vcontext.VideoProcessorSetStreamDestRect(&processor, 0, TRUE, Some(&dst_rect));
                vcontext.VideoProcessorSetOutputTargetRect(&processor, TRUE, Some(&target_rect));
                vcontext.VideoProcessorSetOutputBackgroundColor(&processor, FALSE, &black_bg);

                let input_desc = D3D11_TEXTURE2D_DESC {
                    Width: src_w,
                    Height: src_h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: src_format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut input_tex: Option<ID3D11Texture2D> = None;
                device
                    .CreateTexture2D(&input_desc, None, Some(&mut input_tex))
                    .map_err(hr)?;
                let input_tex =
                    input_tex.ok_or_else(|| RecorderError::Other("no input texture".into()))?;

                let ivd = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: 0,
                        },
                    },
                };
                let mut in_view: Option<ID3D11VideoProcessorInputView> = None;
                vdevice
                    .CreateVideoProcessorInputView(&input_tex, &enumerator, &ivd, Some(&mut in_view))
                    .map_err(hr)?;
                let in_view =
                    in_view.ok_or_else(|| RecorderError::Other("no vp input view".into()))?;

                let nv12_desc = D3D11_TEXTURE2D_DESC {
                    Width: dst_w,
                    Height: dst_h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                const NV12_POOL_SIZE: usize = 4;
                let mut slots = Vec::with_capacity(NV12_POOL_SIZE);
                let ovd = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                    },
                };
                for _ in 0..NV12_POOL_SIZE {
                    let mut nv12: Option<ID3D11Texture2D> = None;
                    device
                        .CreateTexture2D(&nv12_desc, None, Some(&mut nv12))
                        .map_err(hr)?;
                    let nv12 =
                        nv12.ok_or_else(|| RecorderError::Other("no nv12 texture".into()))?;
                    let mut out_view: Option<ID3D11VideoProcessorOutputView> = None;
                    vdevice
                        .CreateVideoProcessorOutputView(
                            &nv12,
                            &enumerator,
                            &ovd,
                            Some(&mut out_view),
                        )
                        .map_err(hr)?;
                    let out_view = out_view
                        .ok_or_else(|| RecorderError::Other("no vp output view".into()))?;
                    slots.push((nv12, out_view));
                }

                Ok(Self {
                    device: device.clone(),
                    vdevice,
                    vcontext,
                    context: context.clone(),
                    processor,
                    enumerator,
                    input_tex,
                    in_view,
                    slots,
                    cur_slot: 0,
                    src_w,
                    src_h,
                    src_format,
                    src_rotation,
                    dst_w,
                    dst_h,
                    fps,
                    optimal_speed,
                })
            }
        }

        /// Rebuilds the input texture and video processor rects whenever the
        /// captured frame resolution, pixel format, or rotation changes.
        pub fn ensure_source(
            &mut self,
            src_w: u32,
            src_h: u32,
            src_format: DXGI_FORMAT,
            src_rotation: DXGI_MODE_ROTATION,
        ) -> RResult<bool> {
            if src_w == 0 || src_h == 0 {
                return Err(RecorderError::Other("empty capture frame dimensions".into()));
            }
            let norm_fmt = normalize_vp_input_format(src_format);
            if src_w == self.src_w
                && src_h == self.src_h
                && norm_fmt == self.src_format
                && src_rotation == self.src_rotation
            {
                return Ok(false);
            }
            log::info!(
                "[kage] source mode change: {}x{} -> {}x{} (fmt={:?})",
                self.src_w,
                self.src_h,
                src_w,
                src_h,
                norm_fmt
            );
            *self = Self::new(
                &self.device,
                &self.context,
                src_w,
                src_h,
                norm_fmt,
                src_rotation,
                self.dst_w,
                self.dst_h,
                self.fps,
                self.optimal_speed,
            )?;
            Ok(true)
        }

        pub fn convert(
            &mut self,
            src: &ID3D11Texture2D,
            src_rotation: DXGI_MODE_ROTATION,
        ) -> RResult<&ID3D11Texture2D> {
            unsafe {
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                src.GetDesc(&mut desc);
                self.ensure_source(desc.Width, desc.Height, desc.Format, src_rotation)?;

                self.cur_slot = (self.cur_slot + 1) % self.slots.len();
                self.context.CopyResource(&self.input_tex, src);

                let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                    Enable: TRUE,
                    OutputIndex: 0,
                    InputFrameOrField: 0,
                    PastFrames: 0,
                    FutureFrames: 0,
                    pInputSurface: std::mem::ManuallyDrop::new(Some(self.in_view.clone())),
                    ..Default::default()
                }];

                let out_view = &self.slots[self.cur_slot].1;
                let result = self
                    .vcontext
                    .VideoProcessorBlt(&self.processor, out_view, 0, &streams);

                drop(std::mem::ManuallyDrop::take(&mut streams[0].pInputSurface));
                result.map_err(hr)?;
                Ok(&self.slots[self.cur_slot].0)
            }
        }

        pub fn current_nv12(&self) -> &ID3D11Texture2D {
            &self.slots[self.cur_slot].0
        }
    }

    /// A hardware GPU that does not drive the captured display.
    pub(super) struct OtherGpu {
        adapter: IDXGIAdapter1,
        luid: LUID,
        name: String,
        vram_mb: u64,
        pub integrated: bool,
    }

    /// Every other hardware GPU, discrete ones first, then by video memory.
    pub(super) fn other_gpus(display: LUID) -> Vec<OtherGpu> {
        let key = |l: LUID| (l.LowPart, l.HighPart);
        let mut found = list_gpus();
        found.retain(|g| key(g.luid) != key(display));
        found.sort_by_key(|g| (g.integrated, std::cmp::Reverse(g.vram_mb)));
        found
    }

    fn list_gpus() -> Vec<OtherGpu> {
        let mut found = Vec::new();
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return found;
        };
        let mut idx = 0u32;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
            idx += 1;
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
            if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let name = String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_string();
            let vram_mb = (desc.DedicatedVideoMemory / (1024 * 1024)) as u64;
            found.push(OtherGpu {
                adapter,
                luid: desc.AdapterLuid,
                integrated: is_integrated_gpu(&name, vram_mb),
                name,
                vram_mb,
            });
        }
        found
    }

    /// A GPU opened for encoding.
    pub(super) struct EncoderDevice {
        pub device: ID3D11Device,
        pub context: ID3D11DeviceContext,
        pub luid: LUID,
        pub name: String,
        pub vram_mb: u64,
    }

    impl EncoderDevice {
        pub fn open(gpu: &OtherGpu) -> RResult<Self> {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            unsafe {
                D3D11CreateDevice(
                    &gpu.adapter,
                    windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                    Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .map_err(hr)?;
            }
            let device = device.ok_or_else(|| RecorderError::Other("no d3d11 device".into()))?;
            let context = context.ok_or_else(|| RecorderError::Other("no d3d11 context".into()))?;
            let mt: ID3D11Multithread = device.cast().map_err(hr)?;
            let _ = unsafe { mt.SetMultithreadProtected(TRUE) };
            Ok(Self {
                device,
                context,
                luid: gpu.luid,
                name: gpu.name.clone(),
                vram_mb: gpu.vram_mb,
            })
        }
    }

    /// The display GPU, and what the encoder should produce.
    pub(super) struct EncoderRequest<'a> {
        pub display: &'a EncoderDevice,
        pub width: u32,
        pub height: u32,
        pub fps: u32,
        pub bitrate_kbps: u32,
        pub codec: Codec,
        pub performance_mode: bool,
    }

    /// Tries `routes` in order and returns the first GPU encoder that opens. When none does, the
    /// error is `NoEncoder` only if no GPU has an encoder at all; anything else may be temporary.
    pub(super) fn open_gpu_encoder(
        req: &EncoderRequest,
        others: &[OtherGpu],
        routes: &[EncoderRoute],
        inputs: &[EncoderInput],
    ) -> RResult<(HardwareEncoder, EncoderRoute)> {
        let mut failure = RecorderError::NoEncoder;
        for &route in routes {
            let opened = match route {
                EncoderRoute::Display => HardwareEncoder::create(
                    &req.display.device,
                    req.width,
                    req.height,
                    req.fps,
                    req.bitrate_kbps,
                    req.codec,
                    req.performance_mode,
                    &req.display.name,
                    req.display.vram_mb,
                ),
                EncoderRoute::Other(i) => EncoderDevice::open(&others[i])
                    .and_then(|target| HardwareEncoder::create_on(&target, req, inputs)),
            };
            match opened {
                Ok(encoder) => {
                    log::info!(
                        "[kage] encoding with {} on {}, input {:?}",
                        encoder.info.friendly_name,
                        encoder.info.adapter_name,
                        encoder.input
                    );
                    return Ok((encoder, route));
                }
                Err(e) => {
                    log::warn!("[kage] GPU encoder {route:?} did not open: {e}");
                    if !matches!(e, RecorderError::NoEncoder) {
                        failure = e;
                    }
                }
            }
        }
        Err(failure)
    }

    /// Carries NV12 frames from the display GPU to the encoder GPU through system memory.
    /// Each frame is read back one tick later, so the capture thread does not wait for the GPU.
    /// How another GPU's encoder receives frames.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum EncoderInput {
        /// Textures on the encoder's own GPU.
        Texture,
        /// Plain memory; the encoder uploads it. For encoders that refuse our D3D device.
        Memory,
    }

    pub(super) const ALL_INPUTS: &[EncoderInput] = &[EncoderInput::Texture, EncoderInput::Memory];

    enum Uploads {
        Texture(ID3D11DeviceContext, Vec<ID3D11Texture2D>),
        Memory(Vec<IMFMediaBuffer>),
    }

    pub(super) struct FrameBridge {
        src_context: ID3D11DeviceContext,
        width: usize,
        height: usize,
        staging: [ID3D11Texture2D; 2],
        /// Timestamp of the frame that waits in the other staging texture.
        waiting_pts: Option<i64>,
        next: usize,
        uploads: Uploads,
        cur_upload: usize,
    }

    impl FrameBridge {
        pub fn new(
            src_device: &ID3D11Device,
            src_context: &ID3D11DeviceContext,
            dst: &EncoderDevice,
            input: EncoderInput,
            width: u32,
            height: u32,
        ) -> RResult<Self> {
            let nv12 = |device: &ID3D11Device, usage, bind, cpu| -> RResult<ID3D11Texture2D> {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: usage,
                    BindFlags: bind,
                    CPUAccessFlags: cpu,
                    MiscFlags: 0,
                };
                let mut tex: Option<ID3D11Texture2D> = None;
                unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.map_err(hr)?;
                tex.ok_or_else(|| RecorderError::Other("no bridge texture".into()))
            };
            let read = || {
                nv12(src_device, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32)
            };
            let bind = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
            let uploads = match input {
                EncoderInput::Texture => Uploads::Texture(
                    dst.context.clone(),
                    (0..4)
                        .map(|_| nv12(&dst.device, D3D11_USAGE_DEFAULT, bind, 0))
                        .collect::<RResult<_>>()?,
                ),
                // Reused, because the encoder may still read the last few.
                EncoderInput::Memory => Uploads::Memory(
                    (0..8)
                        .map(|_| unsafe { MFCreateMemoryBuffer(width * height * 3 / 2) }.map_err(hr))
                        .collect::<RResult<_>>()?,
                ),
            };
            Ok(Self {
                src_context: src_context.clone(),
                width: width as usize,
                height: height as usize,
                staging: [read()?, read()?],
                waiting_pts: None,
                next: 0,
                uploads,
                cur_upload: 0,
            })
        }

        /// Queues `frame` and returns the previous one, ready for the encoder.
        pub fn exchange(
            &mut self,
            frame: &ID3D11Texture2D,
            pts_hns: i64,
        ) -> RResult<Option<(IMFMediaBuffer, i64)>> {
            unsafe {
                self.src_context.CopyResource(&self.staging[self.next], frame);
                self.src_context.Flush();
                self.next ^= 1;
                let Some(ready_pts) = self.waiting_pts.replace(pts_hns) else {
                    return Ok(None);
                };

                let ready = self.staging[self.next].clone();
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                self.src_context
                    .Map(&ready, 0, D3D11_MAP_READ, 0, Some(&mut map))
                    .map_err(hr)?;
                // Mapped NV12 is the luma rows, then the chroma rows, at one pitch.
                let buffer = self.upload(&map);
                self.src_context.Unmap(&ready, 0);
                Ok(Some((buffer?, ready_pts)))
            }
        }

        unsafe fn upload(&mut self, map: &D3D11_MAPPED_SUBRESOURCE) -> RResult<IMFMediaBuffer> {
            self.cur_upload += 1;
            match &self.uploads {
                Uploads::Texture(context, textures) => {
                    let texture = &textures[self.cur_upload % textures.len()];
                    context.UpdateSubresource(texture, 0, None, map.pData, map.RowPitch, 0);
                    // Without a flush the NVIDIA encoder may not see the new pixels.
                    context.Flush();
                    texture_buffer(texture)
                }
                Uploads::Memory(buffers) => {
                    let buffer = &buffers[self.cur_upload % buffers.len()];
                    let size = self.width * self.height * 3 / 2;
                    let mut to: *mut u8 = std::ptr::null_mut();
                    buffer.Lock(&mut to, None, None).map_err(hr)?;
                    let from = map.pData as *const u8;
                    for row in 0..self.height * 3 / 2 {
                        std::ptr::copy_nonoverlapping(
                            from.add(row * map.RowPitch as usize),
                            to.add(row * self.width),
                            self.width,
                        );
                    }
                    buffer.Unlock().map_err(hr)?;
                    buffer.SetCurrentLength(size as u32).map_err(hr)?;
                    Ok(buffer.clone())
                }
            }
        }
    }

    unsafe fn texture_buffer(texture: &ID3D11Texture2D) -> RResult<IMFMediaBuffer> {
        let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false).map_err(hr)?;
        if let Ok(b2d) = buffer.cast::<IMF2DBuffer>() {
            if let Ok(len) = b2d.GetContiguousLength() {
                let _ = buffer.SetCurrentLength(len);
            }
        }
        Ok(buffer)
    }

    /// Hardware encoders of `subtype` that belong to one GPU.
    pub(super) fn enum_encoders_on(
        luid: LUID,
        subtype: windows::core::GUID,
    ) -> RResult<Vec<(IMFActivate, String)>> {
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1).map_err(hr)?;
            let attrs = attrs.ok_or_else(|| RecorderError::Other("no attributes".into()))?;
            let bytes = std::slice::from_raw_parts(
                &luid as *const LUID as *const u8,
                std::mem::size_of::<LUID>(),
            );
            attrs.SetBlob(&MFT_ENUM_ADAPTER_LUID, bytes).map_err(hr)?;
            let in_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_NV12,
            };
            let out_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: subtype,
            };
            let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFTEnum2(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&in_info),
                Some(&out_info),
                &attrs,
                &mut activates,
                &mut count,
            )
            .map_err(hr)?;
            let mut found = Vec::new();
            if !activates.is_null() {
                for slot in std::slice::from_raw_parts_mut(activates, count as usize) {
                    if let Some(act) = slot.take() {
                        let name = friendly_name(&act);
                        found.push((act, name));
                    }
                }
                windows::Win32::System::Com::CoTaskMemFree(Some(
                    activates as *const std::ffi::c_void,
                ));
            }
            Ok(found)
        }
    }

    /// The first hardware encoder of `subtype` from the vendor of the named GPU.
    unsafe fn encoder_by_vendor(
        adapter_name: &str,
        subtype: windows::core::GUID,
    ) -> RResult<Option<(IMFActivate, String)>> {
        let in_info = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_NV12,
        };
        let out_info = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: subtype,
        };

        let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count: u32 = 0;
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&in_info),
            Some(&out_info),
            &mut activates,
            &mut count,
        )
        .map_err(hr)?;

        let desired_vendor = EncoderVendor::from_friendly_name(adapter_name);
        let mut chosen: Option<(IMFActivate, String, EncoderVendor)> = None;
        if count > 0 && !activates.is_null() {
            let slice = std::slice::from_raw_parts_mut(activates, count as usize);
            for slot in slice.iter_mut() {
                if let Some(act) = slot.take() {
                    let friendly = friendly_name(&act);
                    let mft_vendor = EncoderVendor::from_friendly_name(&friendly);
                    // Another vendor's encoder cannot read textures from this GPU.
                    let known = |v| v != EncoderVendor::MediaFoundationSoftware;
                    if known(mft_vendor) && known(desired_vendor) && mft_vendor != desired_vendor {
                        continue;
                    }
                    let chosen_is_desired = chosen
                        .as_ref()
                        .map(|(_, _, v)| *v == desired_vendor)
                        .unwrap_or(false);
                    if chosen.is_none()
                        || (mft_vendor == desired_vendor && !chosen_is_desired)
                    {
                        chosen = Some((act, friendly, mft_vendor));
                    }
                    // Non-selected `act` drops right here instead of leaking!
                }
            }
            windows::Win32::System::Com::CoTaskMemFree(Some(
                activates as *const std::ffi::c_void,
            ));
        }
        Ok(chosen.map(|(act, name, _)| (act, name)))
    }

    /// Every GPU with its driver, and the encoders Windows lists for it.
    #[cfg(feature = "gpu-test")]
    pub(super) fn describe_encoders() -> RResult<String> {
        use std::fmt::Write as _;
        let _mf = MfSession::new()?;
        let mut out = String::new();
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(hr)?;
        let mut idx = 0u32;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
            idx += 1;
            let desc = unsafe { adapter.GetDesc1() }.map_err(hr)?;
            if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let name = String::from_utf16_lossy(&desc.Description);
            let driver = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.unwrap_or(0);
            let part = |shift: u32| (driver >> shift) & 0xffff;
            let _ = writeln!(
                out,
                "luid_0x{:08X}_0x{:08X} = {}, VRAM {} MB, driver {}.{}.{}.{}",
                desc.AdapterLuid.HighPart,
                desc.AdapterLuid.LowPart,
                name.trim_end_matches('\0'),
                desc.DedicatedVideoMemory / (1024 * 1024),
                part(48),
                part(32),
                part(16),
                part(0)
            );
            for (label, subtype) in [("H.264", MFVideoFormat_H264), ("HEVC", MFVideoFormat_HEVC)] {
                let names = match enum_encoders_on(desc.AdapterLuid, subtype) {
                    Ok(list) if list.is_empty() => "tidak ada".to_string(),
                    Ok(list) => list.into_iter().map(|e| e.1).collect::<Vec<_>>().join(", "),
                    Err(e) => format!("error: {e}"),
                };
                let _ = writeln!(out, "  {label}: {names}");
            }
        }
        Ok(out)
    }

    /// Encodes one second on every GPU with every kind of input, and says which step fails.
    #[cfg(feature = "gpu-test")]
    pub(super) fn check_encoders() -> RResult<String> {
        use std::fmt::Write as _;
        let _mf = MfSession::new()?;
        let gpus = list_gpus();
        let mut out = String::new();
        let Some(first) = gpus.first() else { return Ok(out) };
        let display = EncoderDevice::open(first)?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 1920,
            Height: 1080,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut frame: Option<ID3D11Texture2D> = None;
        unsafe { display.device.CreateTexture2D(&desc, None, Some(&mut frame)) }.map_err(hr)?;
        let frame = frame.ok_or_else(|| RecorderError::Other("no frame".into()))?;
        for gpu in &gpus {
            for codec in [Codec::H264, Codec::Hevc] {
                for &input in ALL_INPUTS {
                    let req = EncoderRequest {
                        display: &display,
                        width: 1920,
                        height: 1080,
                        fps: 60,
                        bitrate_kbps: 12_000,
                        codec,
                        performance_mode: false,
                    };
                    let run = || -> RResult<u32> {
                        let target = EncoderDevice::open(gpu)?;
                        let mut encoder = HardwareEncoder::create_with_input(&target, &req, input)?;
                        let mut packets = 0;
                        for i in 0..75i64 {
                            encoder.drain(|_, _, _, _| packets += 1)?;
                            if i < 60 {
                                encoder.submit(&frame, i * 166_667, 166_667, i == 0)?;
                            }
                            std::thread::sleep(Duration::from_millis(8));
                        }
                        Ok(packets)
                    };
                    let result = match run() {
                        Ok(packets) => format!("{packets} paket dari 60 frame"),
                        Err(e) => format!("GAGAL, {e}"),
                    };
                    let _ = writeln!(out, "{} {codec:?} {input:?}: {result}", gpu.name);
                }
            }
        }
        Ok(out)
    }

    unsafe fn friendly_name(act: &IMFActivate) -> String {
        let mut name = PWSTR::null();
        let mut len = 0u32;
        if act
            .GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut name, &mut len)
            .is_err()
        {
            return "Hardware Encoder".to_string();
        }
        let s = name.to_string().unwrap_or_default();
        windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as *const std::ffi::c_void));
        s
    }

    pub(super) struct HardwareEncoder {
        bridge: Option<FrameBridge>,
        transform: IMFTransform,
        events: Option<IMFMediaEventGenerator>,
        _dxgi_manager: Option<IMFDXGIDeviceManager>,
        /// Set when another GPU encodes.
        pub input: Option<EncoderInput>,
        out_sample_pair: Option<(IMFSample, IMFMediaBuffer, u32)>,
        pub info: EncoderInfo,
        pub header: VideoFormatHeader,
        async_mode: bool,
        pending_input: u32,
        width: u32,
        height: u32,
        fps: u32,
    }

    impl HardwareEncoder {
        pub fn create(
            device: &ID3D11Device,
            width: u32,
            height: u32,
            fps: u32,
            bitrate_kbps: u32,
            codec: Codec,
            performance_mode: bool,
            adapter_name: &str,
            vram_mb: u64,
        ) -> RResult<Self> {
            unsafe {
                let subtype = match codec {
                    Codec::H264 => MFVideoFormat_H264,
                    Codec::Hevc => MFVideoFormat_HEVC,
                };

                let (act, friendly) =
                    encoder_by_vendor(adapter_name, subtype)?.ok_or(RecorderError::NoEncoder)?;
                let transform: IMFTransform = act.ActivateObject().map_err(hr)?;
                Self::open(
                    transform,
                    friendly,
                    true,
                    codec,
                    subtype,
                    Some(device),
                    width,
                    height,
                    fps,
                    bitrate_kbps,
                    performance_mode,
                    adapter_name,
                    vram_mb,
                )
            }
        }

        /// Windows' H.264 encoder on the CPU, for when no GPU encoder works.
        pub fn create_software(req: &EncoderRequest) -> RResult<Self> {
            unsafe {
                let transform: IMFTransform = windows::Win32::System::Com::CoCreateInstance(
                    &CLSID_MSH264EncoderMFT,
                    None,
                    windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
                )
                .map_err(|_| RecorderError::NoEncoder)?;
                Self::open(
                    transform,
                    "Microsoft H.264 Encoder MFT".to_string(),
                    false,
                    Codec::H264,
                    MFVideoFormat_H264,
                    Some(&req.display.device),
                    req.width,
                    req.height,
                    req.fps,
                    req.bitrate_kbps,
                    req.performance_mode,
                    &req.display.name,
                    req.display.vram_mb,
                )
            }
        }

        /// Encodes on `target` while capture stays on the display GPU. Tries `inputs` in order.
        pub fn create_on(
            target: &EncoderDevice,
            req: &EncoderRequest,
            inputs: &[EncoderInput],
        ) -> RResult<Self> {
            let mut failure = RecorderError::NoEncoder;
            for &input in inputs {
                match Self::create_with_input(target, req, input) {
                    Ok(encoder) => return Ok(encoder),
                    Err(RecorderError::NoEncoder) => return Err(RecorderError::NoEncoder),
                    Err(e) => {
                        log::warn!("[kage] {} refused {input:?} input: {e}", target.name);
                        failure = e;
                    }
                }
            }
            Err(failure)
        }

        pub fn create_with_input(
            target: &EncoderDevice,
            req: &EncoderRequest,
            input: EncoderInput,
        ) -> RResult<Self> {
            let subtype = match req.codec {
                Codec::H264 => MFVideoFormat_H264,
                Codec::Hevc => MFVideoFormat_HEVC,
            };
            // Some drivers only work through one of Windows' two encoder lists.
            let mut candidates = enum_encoders_on(target.luid, subtype).unwrap_or_default();
            candidates.truncate(1);
            candidates.extend(unsafe { encoder_by_vendor(&target.name, subtype) }.ok().flatten());

            let mut failure = RecorderError::NoEncoder;
            for (act, friendly) in candidates {
                match Self::activate_on(target, req, input, &act, friendly) {
                    Ok(encoder) => return Ok(encoder),
                    Err(e) => {
                        failure = e;
                        let _ = unsafe { act.ShutdownObject() };
                    }
                }
            }
            Err(failure)
        }

        fn activate_on(
            target: &EncoderDevice,
            req: &EncoderRequest,
            input: EncoderInput,
            act: &IMFActivate,
            friendly: String,
        ) -> RResult<Self> {
            let subtype = match req.codec {
                Codec::H264 => MFVideoFormat_H264,
                Codec::Hevc => MFVideoFormat_HEVC,
            };
            let bridge = FrameBridge::new(
                &req.display.device,
                &req.display.context,
                target,
                input,
                req.width,
                req.height,
            )?;
            unsafe {
                let transform: IMFTransform = act.ActivateObject().map_err(at("activate"))?;
                let mut encoder = Self::open(
                    transform,
                    friendly,
                    true,
                    req.codec,
                    subtype,
                    (input == EncoderInput::Texture).then_some(&target.device),
                    req.width,
                    req.height,
                    req.fps,
                    req.bitrate_kbps,
                    req.performance_mode,
                    &target.name,
                    target.vram_mb,
                )?;
                encoder.bridge = Some(bridge);
                encoder.input = Some(input);
                Ok(encoder)
            }
        }

        #[allow(clippy::too_many_arguments)]
        unsafe fn open(
            transform: IMFTransform,
            friendly: String,
            hardware: bool,
            effective_codec: Codec,
            effective_subtype: windows::core::GUID,
            device: Option<&ID3D11Device>,
            width: u32,
            height: u32,
            fps: u32,
            bitrate_kbps: u32,
            performance_mode: bool,
            adapter_name: &str,
            vram_mb: u64,
        ) -> RResult<Self> {
            {
                if performance_mode && !hardware {
                    log::warn!(
                        "[kage] Game Mode is on but only a software H.264 encoder is available; capture may compete with the game for CPU"
                    );
                }

                let attrs = transform.GetAttributes().ok();
                let mut async_mode = false;
                if let Some(a) = attrs.as_ref() {
                    if a.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 1 {
                        a.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).map_err(at("async unlock"))?;
                        async_mode = true;
                    }
                    let _ = a.SetUINT32(&MF_LOW_LATENCY, 1);
                    if device.is_some() {
                        let _ = a.SetUINT32(&MF_SA_D3D11_AWARE, 1);
                    }
                }

                let mut manager: Option<IMFDXGIDeviceManager> = None;
                if let Some(device) = device {
                    let mut reset_token = 0u32;
                    MFCreateDXGIDeviceManager(&mut reset_token, &mut manager).map_err(hr)?;
                    let manager = manager
                        .as_ref()
                        .ok_or_else(|| RecorderError::Other("no dxgi manager".into()))?;
                    manager.ResetDevice(device, reset_token).map_err(at("reset device"))?;
                    let d3d_res = transform
                        .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize);
                    if hardware {
                        d3d_res.map_err(at("set D3D manager"))?;
                    }
                }

                let out_type = MFCreateMediaType().map_err(hr)?;
                out_type
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                    .map_err(hr)?;
                out_type
                    .SetGUID(&MF_MT_SUBTYPE, &effective_subtype)
                    .map_err(hr)?;
                out_type
                    .SetUINT32(&MF_MT_AVG_BITRATE, bitrate_kbps * 1000)
                    .map_err(hr)?;
                out_type
                    .SetUINT32(
                        &MF_MT_INTERLACE_MODE,
                        MFVideoInterlace_Progressive.0 as u32,
                    )
                    .map_err(hr)?;
                set_attr_size(&out_type, &MF_MT_FRAME_SIZE, width, height)?;
                set_attr_ratio(&out_type, &MF_MT_FRAME_RATE, fps, 1)?;
                set_attr_ratio(&out_type, &MF_MT_PIXEL_ASPECT_RATIO, 1, 1)?;
                if effective_codec == Codec::H264 {
                    out_type
                        .SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                        .map_err(hr)?;
                }
                let _ = out_type.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, fps);
                transform.SetOutputType(0, &out_type, 0).map_err(at("output type"))?;

                let in_type = MFCreateMediaType().map_err(hr)?;
                in_type
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                    .map_err(hr)?;
                in_type
                    .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                    .map_err(hr)?;
                in_type
                    .SetUINT32(
                        &MF_MT_INTERLACE_MODE,
                        MFVideoInterlace_Progressive.0 as u32,
                    )
                    .map_err(hr)?;
                set_attr_size(&in_type, &MF_MT_FRAME_SIZE, width, height)?;
                set_attr_ratio(&in_type, &MF_MT_FRAME_RATE, fps, 1)?;
                set_attr_ratio(&in_type, &MF_MT_PIXEL_ASPECT_RATIO, 1, 1)?;
                transform.SetInputType(0, &in_type, 0).map_err(at("input type"))?;

                if let Ok(codec_api) = transform.cast::<ICodecAPI>() {
                    let _ = set_codec_u32(&codec_api, &CODECAPI_AVEncCommonRateControlMode, 0);
                    let _ = set_codec_u32(
                        &codec_api,
                        &CODECAPI_AVEncCommonMeanBitRate,
                        bitrate_kbps * 1000,
                    );
                    let _ = set_codec_u32(&codec_api, &CODECAPI_AVEncCommonLowLatency, 1);
                    let _ = set_codec_u32(&codec_api, &CODECAPI_AVEncMPVGOPSize, fps);
                    let _ = set_codec_u32(&codec_api, &CODECAPI_AVEncVideoMaxNumRefFrame, 1);
                    let low_impact = performance_mode || is_integrated_gpu(adapter_name, vram_mb);
                    if low_impact {
                        if performance_mode {
                            let _ = set_codec_u32(&codec_api, &CODECAPI_AVEncCommonQuality, 55);
                        }
                        // AVEncCommonQualityVsSpeed: 0 = fastest / lowest quality, 100 = slowest / highest quality.
                        let _ = set_codec_u32(&codec_api, &CODECAPI_AVEncCommonQualityVsSpeed, 20);
                        let _ = set_codec_u32(&codec_api, &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
                    }
                }

                let events: Option<IMFMediaEventGenerator> = if async_mode {
                    transform.cast().ok()
                } else {
                    None
                };

                transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                    .map_err(at("begin streaming"))?;
                transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                    .map_err(at("start of stream"))?;

                let negotiated = transform.GetOutputCurrentType(0).map_err(at("current output type"))?;
                let mut sequence_header = Vec::new();
                if let Ok(size) = negotiated.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                    if size > 0 {
                        sequence_header.resize(size as usize, 0u8);
                        let _ = negotiated
                            .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut sequence_header, None);
                    }
                }

                let out_stream_info = transform
                    .GetOutputStreamInfo(0)
                    .map(|i| (i.dwFlags, i.cbSize))
                    .unwrap_or((0, 0));
                let provides_samples =
                    (out_stream_info.0 & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0;
                let out_sample_pair = if !provides_samples {
                    let cap = out_stream_info.1.max((width * height).max(65536));
                    let b = MFCreateMemoryBuffer(cap).map_err(hr)?;
                    let s = MFCreateSample().map_err(hr)?;
                    s.AddBuffer(&b).map_err(hr)?;
                    Some((s, b, cap))
                } else {
                    None
                };

                let vendor = if hardware {
                    EncoderVendor::from_friendly_name(&friendly)
                } else {
                    EncoderVendor::MediaFoundationSoftware
                };

                Ok(Self {
                    bridge: None,
                    input: None,
                    transform,
                    events,
                    _dxgi_manager: manager,
                    out_sample_pair,
                    info: EncoderInfo {
                        vendor,
                        friendly_name: friendly,
                        codec: effective_codec.as_str().to_string(),
                        hardware,
                        adapter_name: adapter_name.to_string(),
                        dedicated_vram_mb: vram_mb,
                    },
                    header: VideoFormatHeader {
                        width,
                        height,
                        fps_num: fps,
                        fps_den: 1,
                        bitrate: bitrate_kbps * 1000,
                        profile: eAVEncH264VProfile_High.0 as u32,
                        codec: if effective_codec == Codec::H264 { 0 } else { 1 },
                        sequence_header,
                    },
                    async_mode,
                    pending_input: 0,
                    width,
                    height,
                    fps,
                })
            }
        }

        /// Feeds one NV12 texture. Returns `Ok(true)` if the MFT accepted the
        /// frame, `Ok(false)` if the encoder was not requesting input (so the
        /// caller keeps `force_key` armed instead of silently clearing it).
        pub fn submit(
            &mut self,
            texture: &ID3D11Texture2D,
            pts_hns: i64,
            duration_hns: i64,
            force_key: bool,
        ) -> RResult<bool> {
            unsafe {
                if self.async_mode {
                    self.pump_events()?;
                    if self.pending_input == 0 {
                        return Ok(false);
                    }
                }

                let mut pts_hns = pts_hns;
                let mut bridged = None;
                if let Some(bridge) = self.bridge.as_mut() {
                    let Some((buffer, pts)) = bridge.exchange(texture, pts_hns)? else {
                        // The first frame waits one tick; a new encoder starts on a keyframe.
                        return Ok(true);
                    };
                    bridged = Some(buffer);
                    pts_hns = pts;
                }
                let buffer = match bridged {
                    Some(buffer) => buffer,
                    None => texture_buffer(texture)?,
                };

                let sample = MFCreateSample().map_err(hr)?;
                sample.AddBuffer(&buffer).map_err(hr)?;
                sample.SetSampleTime(pts_hns).map_err(hr)?;
                sample.SetSampleDuration(duration_hns).map_err(hr)?;
                if force_key {
                    let _ = sample.SetUINT32(&MFSampleExtension_CleanPoint, 1);
                    if let Ok(codec_api) = self.transform.cast::<ICodecAPI>() {
                        let _ = set_codec_u32(&codec_api, &CODECAPI_AVEncVideoForceKeyFrame, 1);
                    }
                }

                match self.transform.ProcessInput(0, &sample, 0) {
                    Ok(()) => {
                        if self.async_mode {
                            self.pending_input = self.pending_input.saturating_sub(1);
                        }
                        Ok(true)
                    }
                    Err(e) if e.code() == MF_E_NOTACCEPTING => Ok(false),
                    Err(e) => Err(hr(e)),
                }
            }
        }

        /// Drains every ready access unit into `sink` and pumps async events.
        pub fn drain(&mut self, mut sink: impl FnMut(&[u8], i64, i64, bool)) -> RResult<()> {
            unsafe {
                if self.async_mode {
                    self.pump_events()?;
                }

                loop {
                    let mut status = 0u32;
                    let provided = if let Some((ref s, ref b, _)) = self.out_sample_pair {
                        let _ = b.SetCurrentLength(0);
                        Some(s.clone())
                    } else {
                        None
                    };
                    let mut out = [MFT_OUTPUT_DATA_BUFFER {
                        dwStreamID: 0,
                        pSample: std::mem::ManuallyDrop::new(provided),
                        dwStatus: 0,
                        pEvents: std::mem::ManuallyDrop::new(None),
                    }];

                    let result = self.transform.ProcessOutput(0, &mut out, &mut status);
                    let sample_opt = std::mem::ManuallyDrop::take(&mut out[0].pSample);
                    drop(std::mem::ManuallyDrop::take(&mut out[0].pEvents));

                    match result {
                        Ok(()) => {}
                        Err(e)
                            if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT
                                || e.code() == MF_E_TRANSFORM_STREAM_CHANGE =>
                        {
                            if e.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                                self.renegotiate_output()?;
                                continue;
                            }
                            return Ok(());
                        }
                        Err(e) if e.code() == E_UNEXPECTED => return Ok(()),
                        Err(e) => return Err(hr(e)),
                    }

                    let Some(sample) = sample_opt else {
                        return Ok(());
                    };

                    let pts = sample.GetSampleTime().unwrap_or(0);
                    let dur = sample
                        .GetSampleDuration()
                        .unwrap_or(HNS_PER_SECOND / self.fps.max(1) as i64);
                    let keyframe =
                        sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 1;

                    let buffer = sample.ConvertToContiguousBuffer().map_err(hr)?;
                    let mut ptr: *mut u8 = std::ptr::null_mut();
                    let mut max_len = 0u32;
                    let mut cur_len = 0u32;
                    buffer
                        .Lock(&mut ptr, Some(&mut max_len), Some(&mut cur_len))
                        .map_err(hr)?;
                    if cur_len > 0 && !ptr.is_null() {
                        let slice = std::slice::from_raw_parts(ptr, cur_len as usize);
                        sink(slice, pts, dur, keyframe);
                    }
                    let _ = buffer.Unlock();
                }
            }
        }

        /// Non-blocking event pump: drains *all* queued MFT events so
        /// `HaveOutput` never masks a subsequent `NeedInput` (fixing 60->30 FPS drops).
        unsafe fn pump_events(&mut self) -> RResult<()> {
            let Some(gen) = self.events.as_ref() else {
                self.pending_input = 1;
                return Ok(());
            };

            let flags = MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(MF_EVENT_FLAG_NO_WAIT.0);
            loop {
                let evt = match gen.GetEvent(flags) {
                    Ok(e) => e,
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                    Err(e) if e.code() == MF_E_MULTIPLE_SUBSCRIBERS => return Ok(()),
                    Err(e) => return Err(hr(e)),
                };
                let kind = evt.GetType().unwrap_or(0);
                if let EventKind::NeedInput = me_transform_need_input_or(kind) {
                    self.pending_input = self.pending_input.saturating_add(1);
                }
            }
        }

        unsafe fn renegotiate_output(&mut self) -> RResult<()> {
            let available = self.transform.GetOutputAvailableType(0, 0).map_err(hr)?;
            self.transform.SetOutputType(0, &available, 0).map_err(hr)?;
            if let Ok(size) = available.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                if size > 0 {
                    let mut hdr = vec![0u8; size as usize];
                    if available
                        .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut hdr, None)
                        .is_ok()
                    {
                        self.header.sequence_header = hdr;
                    }
                }
            }
            Ok(())
        }

        pub fn flush(&mut self) {
            unsafe {
                let _ = self
                    .transform
                    .ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            }
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }
    }

    impl Drop for HardwareEncoder {
        fn drop(&mut self) {
            unsafe {
                let _ = self
                    .transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
                let _ = self
                    .transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            }
        }
    }

    pub(super) enum EventKind {
        NeedInput,
        HaveOutput,
        DrainComplete,
        Other,
    }

    fn me_transform_need_input_or(kind: u32) -> EventKind {
        const NEED_INPUT: u32 = 601;
        const HAVE_OUTPUT: u32 = 602;
        const DRAIN_COMPLETE: u32 = 603;
        match kind {
            NEED_INPUT => EventKind::NeedInput,
            HAVE_OUTPUT => EventKind::HaveOutput,
            DRAIN_COMPLETE => EventKind::DrainComplete,
            _ => EventKind::Other,
        }
    }

    pub(super) fn set_attr_size(
        t: &IMFMediaType,
        key: &windows::core::GUID,
        w: u32,
        h: u32,
    ) -> RResult<()> {
        unsafe { t.SetUINT64(key, ((w as u64) << 32) | h as u64).map_err(hr) }
    }

    pub(super) fn set_attr_ratio(
        t: &IMFMediaType,
        key: &windows::core::GUID,
        num: u32,
        den: u32,
    ) -> RResult<()> {
        unsafe {
            t.SetUINT64(key, ((num as u64) << 32) | den as u64)
                .map_err(hr)
        }
    }

    unsafe fn set_codec_u32(
        api: &ICodecAPI,
        key: &windows::core::GUID,
        value: u32,
    ) -> windows::core::Result<()> {
        let v = windows::core::VARIANT::from(value);
        api.SetValue(key, &v)
    }

    unsafe fn add_aac_stream(writer: &IMFSinkWriter) -> RResult<u32> {
        let atype = MFCreateMediaType().map_err(hr)?;
        atype
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .map_err(hr)?;
        atype
            .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)
            .map_err(hr)?;
        atype
            .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)
            .map_err(hr)?;
        atype.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2).map_err(hr)?;
        atype
            .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
            .map_err(hr)?;
        atype
            .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)
            .map_err(hr)?;
        atype.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).map_err(hr)?;
        atype
            .SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)
            .map_err(hr)?;
        let s = writer.AddStream(&atype).map_err(hr)?;
        writer.SetInputMediaType(s, &atype, None).map_err(hr)?;
        Ok(s)
    }

    unsafe fn create_mp4_sink_writer(
        path: &Path,
        header: &VideoFormatHeader,
        with_audio: bool,
        with_audio_mic: bool,
    ) -> RResult<(IMFSinkWriter, u32, Option<u32>, Option<u32>)> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let attrs = {
            let mut a: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut a, 6).map_err(hr)?;
            a.ok_or_else(|| RecorderError::Other("no sink attributes".into()))?
        };
        attrs
            .SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)
            .map_err(hr)?;
        let _ = attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1);
        let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 0);
        let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);

        let writer = MFCreateSinkWriterFromURL(PCWSTR(wide.as_ptr()), None, &attrs).map_err(hr)?;

        let subtype = if header.codec == 0 {
            MFVideoFormat_H264
        } else {
            MFVideoFormat_HEVC
        };
        let vtype = MFCreateMediaType().map_err(hr)?;
        vtype
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(hr)?;
        vtype.SetGUID(&MF_MT_SUBTYPE, &subtype).map_err(hr)?;
        vtype
            .SetUINT32(&MF_MT_AVG_BITRATE, header.bitrate)
            .map_err(hr)?;
        vtype
            .SetUINT32(
                &MF_MT_INTERLACE_MODE,
                MFVideoInterlace_Progressive.0 as u32,
            )
            .map_err(hr)?;
        set_attr_size(&vtype, &MF_MT_FRAME_SIZE, header.width, header.height)?;
        set_attr_ratio(&vtype, &MF_MT_FRAME_RATE, header.fps_num, header.fps_den)?;
        set_attr_ratio(&vtype, &MF_MT_PIXEL_ASPECT_RATIO, 1, 1)?;
        if !header.sequence_header.is_empty() {
            let _ = vtype.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &header.sequence_header);
        }
        if header.codec == 0 {
            let _ = vtype.SetUINT32(&MF_MT_MPEG2_PROFILE, header.profile);
        }
        let vstream = writer.AddStream(&vtype).map_err(hr)?;
        writer.SetInputMediaType(vstream, &vtype, None).map_err(hr)?;

        let astream = if with_audio {
            Some(add_aac_stream(&writer)?)
        } else {
            None
        };
        let astream_mic = if with_audio_mic {
            Some(add_aac_stream(&writer)?)
        } else {
            None
        };

        writer.BeginWriting().map_err(hr)?;
        Ok((writer, vstream, astream, astream_mic))
    }

    pub(super) fn mux(
        path: &Path,
        header: &VideoFormatHeader,
        video: &[EncodedPacket],
        audio: &[EncodedPacket],
        audio_mic: &[EncodedPacket],
    ) -> RResult<()> {
        unsafe {
            let _session = MfSession::new()?;
            let (writer, vstream, astream, astream_mic) = create_mp4_sink_writer(
                path,
                header,
                !audio.is_empty(),
                !audio_mic.is_empty(),
            )?;

            let base_pts = video.first().map(|p| p.pts_hns).unwrap_or(0);
            let mut vi = 0usize;
            let mut ai = 0usize;
            let mut mi = 0usize;
            let has_audio = astream.is_some();
            let has_mic = astream_mic.is_some();

            loop {
                let v_pts = video.get(vi).map(|p| (p.pts_hns - base_pts).max(0));
                let a_pts = if has_audio {
                    audio.get(ai).map(|p| (p.pts_hns - base_pts).max(0))
                } else {
                    None
                };
                let m_pts = if has_mic {
                    audio_mic.get(mi).map(|p| (p.pts_hns - base_pts).max(0))
                } else {
                    None
                };

                let next = [
                    v_pts.map(|t| (t, 0u8)),
                    a_pts.map(|t| (t, 1u8)),
                    m_pts.map(|t| (t, 2u8)),
                ]
                .into_iter()
                .flatten()
                .min();

                let Some((_, pick)) = next else { break };
                match pick {
                    0 => {
                        let pkt = &video[vi];
                        vi += 1;
                        let t = (pkt.pts_hns - base_pts).max(0);
                        let sample = make_sample(&pkt.data, t, pkt.duration_hns, pkt.keyframe)?;
                        writer.WriteSample(vstream, &sample).map_err(hr)?;
                    }
                    1 => {
                        if let Some(s) = astream {
                            let pkt = &audio[ai];
                            ai += 1;
                            let t = (pkt.pts_hns - base_pts).max(0);
                            let sample = make_sample(&pkt.data, t, pkt.duration_hns, true)?;
                            writer.WriteSample(s, &sample).map_err(hr)?;
                        }
                    }
                    _ => {
                        if let Some(s) = astream_mic {
                            let pkt = &audio_mic[mi];
                            mi += 1;
                            let t = (pkt.pts_hns - base_pts).max(0);
                            let sample = make_sample(&pkt.data, t, pkt.duration_hns, true)?;
                            writer.WriteSample(s, &sample).map_err(hr)?;
                        }
                    }
                }
            }

            writer.Finalize().map_err(hr)?;
            Ok(())
        }
    }

    struct DirectWriterGuard(Arc<SharedState>);
    impl Drop for DirectWriterGuard {
        fn drop(&mut self) {
            *self.0.direct_tx.lock() = None;
            self.0.recording_active.store(false, Ordering::Release);
            *self.0.recording_started_at.lock() = None;
            *self.0.recording_path.write() = None;
        }
    }

    /// Streams encoded H.264/HEVC + AAC packets straight to an MP4 on disk
    /// (`Alt + R`), holding zero history in RAM. Waits for the first video
    /// keyframe before opening the `IMFSinkWriter` stream timeline.
    pub(super) fn run_direct_writer(
        path: &Path,
        header: &VideoFormatHeader,
        rx: mpsc::Receiver<EncodedPacket>,
        rec_bytes: Arc<AtomicU64>,
        include_audio: bool,
        include_audio_mic: bool,
        shared: Arc<SharedState>,
    ) -> RResult<(f32, u64, bool)> {
        unsafe {
            let _guard = DirectWriterGuard(Arc::clone(&shared));
            let _session = MfSession::new()?;
            let mut writer_tuple: Option<(IMFSinkWriter, u32, Option<u32>, Option<u32>)> = None;
            let mut base_pts: Option<i64> = None;
            let mut expected_gen: Option<u32> = None;
            let mut last_pts_end: i64 = 0;
            let mut wrote_audio = false;
            let mut buffered_audio: VecDeque<EncodedPacket> = VecDeque::with_capacity(128);
            let mut buffered_audio_mic: VecDeque<EncodedPacket> = VecDeque::with_capacity(128);
            let mut last_free_check = Instant::now();
            let mut write_err: Option<RecorderError> = None;

            while let Ok(pkt) = rx.recv() {
                if base_pts.is_none() {
                    match pkt.track {
                        TrackKind::Video if pkt.keyframe => {
                            let bp = pkt.pts_hns;
                            base_pts = Some(bp);
                            expected_gen = Some(pkt.generation);
                            let wt = create_mp4_sink_writer(
                                path,
                                header,
                                include_audio,
                                include_audio_mic,
                            )?;
                            if let Some(astream) = wt.2 {
                                for ap in buffered_audio.drain(..) {
                                    if ap.generation == pkt.generation
                                        && ap.pts_hns + ap.duration_hns >= bp
                                    {
                                        let t = (ap.pts_hns - bp).max(0);
                                        let s = make_sample(&ap.data, t, ap.duration_hns, true)?;
                                        wt.0.WriteSample(astream, &s).map_err(hr)?;
                                        rec_bytes.fetch_add(ap.data.len() as u64, Ordering::Relaxed);
                                        wrote_audio = true;
                                    }
                                }
                            } else {
                                buffered_audio.clear();
                            }
                            if let Some(astream_mic) = wt.3 {
                                for mp in buffered_audio_mic.drain(..) {
                                    if mp.generation == pkt.generation
                                        && mp.pts_hns + mp.duration_hns >= bp
                                    {
                                        let t = (mp.pts_hns - bp).max(0);
                                        let s = make_sample(&mp.data, t, mp.duration_hns, true)?;
                                        wt.0.WriteSample(astream_mic, &s).map_err(hr)?;
                                        rec_bytes.fetch_add(mp.data.len() as u64, Ordering::Relaxed);
                                        wrote_audio = true;
                                    }
                                }
                            } else {
                                buffered_audio_mic.clear();
                            }
                            let vs = make_sample(&pkt.data, 0, pkt.duration_hns, true)?;
                            wt.0.WriteSample(wt.1, &vs).map_err(hr)?;
                            rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
                            last_pts_end = pkt.duration_hns.max(0);
                            writer_tuple = Some(wt);
                        }
                        TrackKind::Audio if include_audio => {
                            if buffered_audio.len() >= 128 {
                                buffered_audio.pop_front();
                            }
                            buffered_audio.push_back(pkt);
                        }
                        TrackKind::AudioMic if include_audio_mic => {
                            if buffered_audio_mic.len() >= 128 {
                                buffered_audio_mic.pop_front();
                            }
                            buffered_audio_mic.push_back(pkt);
                        }
                        _ => {}
                    }
                    continue;
                }

                if last_free_check.elapsed() >= Duration::from_secs(2) {
                    last_free_check = Instant::now();
                    if let Some(free) = free_disk_bytes(path) {
                        if free < 32 * 1024 * 1024 {
                            *shared.last_error.write() = Some(
                                "Low disk space (< 32 MB free): finalized recording early.".into(),
                            );
                            break;
                        }
                    }
                }

                let bp = base_pts.unwrap();
                let gen_ok = expected_gen == Some(pkt.generation);
                if !gen_ok {
                    // Graphics device reset mid-recording: finalize cleanly rather
                    // than mixing incompatible encoder streams.
                    break;
                }

                if let Some((ref writer, vstream, astream, astream_mic)) = writer_tuple {
                    let res = match pkt.track {
                        TrackKind::Video => {
                            let rel = (pkt.pts_hns - bp).max(0);
                            let s = make_sample(&pkt.data, rel, pkt.duration_hns, pkt.keyframe)?;
                            last_pts_end = last_pts_end.max(rel + pkt.duration_hns);
                            rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
                            writer.WriteSample(vstream, &s).map_err(hr)
                        }
                        TrackKind::Audio => {
                            if let Some(astream) = astream {
                                if pkt.pts_hns + pkt.duration_hns >= bp {
                                    let rel = (pkt.pts_hns - bp).max(0);
                                    let s = make_sample(&pkt.data, rel, pkt.duration_hns, true)?;
                                    rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
                                    wrote_audio = true;
                                    writer.WriteSample(astream, &s).map_err(hr)
                                } else {
                                    Ok(())
                                }
                            } else {
                                Ok(())
                            }
                        }
                        TrackKind::AudioMic => {
                            if let Some(astream_mic) = astream_mic {
                                if pkt.pts_hns + pkt.duration_hns >= bp {
                                    let rel = (pkt.pts_hns - bp).max(0);
                                    let s = make_sample(&pkt.data, rel, pkt.duration_hns, true)?;
                                    rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
                                    wrote_audio = true;
                                    writer.WriteSample(astream_mic, &s).map_err(hr)
                                } else {
                                    Ok(())
                                }
                            } else {
                                Ok(())
                            }
                        }
                    };
                    if let Err(e) = res {
                        write_err = Some(e);
                        break;
                    }
                }
            }

            if let Some((writer, _, _, _)) = writer_tuple {
                let fin_res = writer.Finalize().map_err(hr);
                let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                let dur = (last_pts_end as f64 / HNS_PER_SECOND as f64) as f32;
                if let Some(e) = write_err {
                    if fin_res.is_ok() && size_bytes > 0 {
                        *shared.last_error.write() = Some(format!(
                            "Recording stopped early due to write error ({e}); partial clip saved."
                        ));
                        return Ok((dur, size_bytes, wrote_audio));
                    }
                    return Err(e);
                }
                fin_res?;
                Ok((dur, size_bytes, wrote_audio))
            } else {
                Err(RecorderError::Other(
                    "recording stopped before a keyframe was captured".into(),
                ))
            }
        }
    }

    unsafe fn make_sample(
        data: &[u8],
        pts: i64,
        dur: i64,
        keyframe: bool,
    ) -> RResult<IMFSample> {
        let buffer = MFCreateMemoryBuffer(data.len() as u32).map_err(hr)?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        buffer.Lock(&mut ptr, None, None).map_err(hr)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        buffer.Unlock().map_err(hr)?;
        buffer.SetCurrentLength(data.len() as u32).map_err(hr)?;

        let sample = MFCreateSample().map_err(hr)?;
        sample.AddBuffer(&buffer).map_err(hr)?;
        sample.SetSampleTime(pts).map_err(hr)?;
        sample.SetSampleDuration(dur).map_err(hr)?;
        if keyframe {
            let _ = sample.SetUINT32(&MFSampleExtension_CleanPoint, 1);
        }
        Ok(sample)
    }

    pub(super) fn rss_bytes() -> u64 {
        unsafe {
            let mut pmc = PROCESS_MEMORY_COUNTERS::default();
            let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, size).is_ok() {
                pmc.WorkingSetSize as u64
            } else {
                0
            }
        }
    }

    pub(super) fn apply_capture_thread_priority(performance_mode: bool, integrated_gpu: bool) {
        let priority = match (performance_mode, integrated_gpu) {
            (true, true) => THREAD_PRIORITY_BELOW_NORMAL,
            (true, false) | (false, true) => THREAD_PRIORITY_NORMAL,
            (false, false) => THREAD_PRIORITY_ABOVE_NORMAL,
        };
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), priority);
        }
    }

    pub(super) fn boost_thread(performance_mode: bool) {
        apply_capture_thread_priority(performance_mode, false);
    }

    pub(super) fn capture_loop(
        shared: Arc<SharedState>,
        mut cfg: RecorderConfig,
        fmt: Arc<Mutex<Option<VideoFormatHeader>>>,
        clock: Arc<super::QpcClock>,
    ) {
        let _timer_guard = HighResTimerGuard::new();
        let _session = match MfSession::new() {
            Ok(s) => s,
            Err(e) => {
                shared.fail(format!("Media Foundation unavailable: {e}"));
                shared.running.store(false, Ordering::Release);
                return;
            }
        };

        let mut backoff_ms = 40u64;
        let mut locked_canvas: Option<(u32, u32)> = None;
        let mut startup_failures = 0u32;
        let mut warned_igpu_game_mode = false;
        // Set when another GPU fails or falls behind: encoding stays on the display GPU until the
        // engine is started again.
        let mut other_gpu_failed = false;
        let mut other_gpu_inputs = ALL_INPUTS;
        #[cfg(feature = "gpu-test")]
        if std::env::var("KAGE_ENCODER_INPUT").is_ok_and(|v| v == "memory") {
            other_gpu_inputs = &[EncoderInput::Memory];
        }

        'outer: while !shared.stop_requested.load(Ordering::Acquire) {
            let mut gfx = match GraphicsStack::create(cfg.monitor_index) {
                Ok(g) => g,
                Err(e) => {
                    startup_failures += 1;
                    shared.set_state(EngineState::Recovering);
                    if matches!(e, RecorderError::NoSuchMonitor(_)) || startup_failures >= 5 {
                        shared.fail(format!("{e}"));
                    } else {
                        log::warn!("[kage] transient capture init failure ({startup_failures}): {e}");
                    }
                    std::thread::sleep(Duration::from_millis(backoff_ms));
                    backoff_ms = (backoff_ms * 2).min(2_000);
                    continue 'outer;
                }
            };

            let integrated_gpu = is_integrated_gpu(&gfx.adapter_name, gfx.vram_mb);
            *shared.integrated_gpu.write() = integrated_gpu;
            *shared.display_adapter.write() = (gfx.adapter_name.clone(), gfx.vram_mb);
            apply_capture_thread_priority(cfg.performance_mode, integrated_gpu);
            let low_impact = cfg.performance_mode || integrated_gpu;
            if low_impact {
                if let Ok(dxgi_dev) = gfx.device.cast::<IDXGIDevice>() {
                    let _ = unsafe { dxgi_dev.SetGPUThreadPriority(-4) };
                }
            }
            if integrated_gpu && cfg.performance_mode {
                cfg.target_fps = cfg.target_fps.min(30);
                cfg.max_height = if cfg.max_height == 0 {
                    720
                } else {
                    cfg.max_height.min(720)
                };
                cfg.bitrate_kbps = cfg.bitrate_kbps.min(6_000);
            } else if integrated_gpu && !warned_igpu_game_mode {
                warned_igpu_game_mode = true;
                log::warn!(
                    "[kage] integrated GPU detected ({}, {} MB VRAM) with Game Mode off; applying low-impact capture profile — enabling Game Mode is recommended for best gaming FPS",
                    gfx.adapter_name,
                    gfx.vram_mb
                );
            }
            *shared.effective_target_fps.write() = cfg.target_fps;
            *shared.effective_bitrate_kbps.write() = cfg.bitrate_kbps;

            let (mut dst_w, mut dst_h) = locked_canvas.unwrap_or_else(|| {
                let dims = compute_canvas_dimensions(
                    gfx.src_width,
                    gfx.src_height,
                    cfg.width,
                    cfg.height,
                    cfg.max_height,
                );
                locked_canvas = Some(dims);
                dims
            });

            let mut converter = match ColorConverter::new(
                &gfx.device,
                &gfx.context,
                gfx.src_width,
                gfx.src_height,
                gfx.src_format,
                gfx.src_rotation,
                dst_w,
                dst_h,
                cfg.target_fps,
                low_impact,
            ) {
                Ok(c) => c,
                Err(e) => {
                    startup_failures += 1;
                    shared.set_state(EngineState::Recovering);
                    if startup_failures >= 5 {
                        shared.fail(format!("video processor: {e}"));
                    } else {
                        log::warn!("[kage] transient video processor init failure ({startup_failures}): {e}");
                    }
                    std::thread::sleep(Duration::from_millis(backoff_ms));
                    backoff_ms = (backoff_ms * 2).min(2_000);
                    continue 'outer;
                }
            };

            let display = EncoderDevice {
                device: gfx.device.clone(),
                context: gfx.context.clone(),
                luid: gfx.adapter_luid,
                name: gfx.adapter_name.clone(),
                vram_mb: gfx.vram_mb,
            };
            let on_battery = crate::power::read_power_state().is_ok_and(|p| p.on_battery);
            let choice = if other_gpu_failed { EncoderGpu::Display } else { cfg.encoder_gpu };
            #[allow(unused_mut)]
            let mut others = other_gpus(gfx.adapter_luid);
            #[allow(unused_mut)]
            let mut routes = {
                let integrated: Vec<bool> = others.iter().map(|g| g.integrated).collect();
                encoder_routes(choice, integrated_gpu, &integrated, on_battery)
            };
            #[cfg(feature = "gpu-test")]
            if choice == EncoderGpu::DisplayCopied {
                others = list_gpus();
                others.truncate(1);
                routes = vec![EncoderRoute::Other(0), EncoderRoute::Display];
            }

            let request = |width, height| EncoderRequest {
                display: &display,
                width,
                height,
                fps: cfg.target_fps,
                bitrate_kbps: cfg.bitrate_kbps,
                codec: cfg.codec,
                performance_mode: cfg.performance_mode,
            };
            let mut opened = open_gpu_encoder(&request(dst_w, dst_h), &others, &routes, other_gpu_inputs);
            let refused_size = matches!(&opened, Err(e) if !matches!(e, RecorderError::NoEncoder));
            if refused_size && (dst_w % 16 != 0 || dst_h % 16 != 0) {
                // Some H.264 hardware MFTs reject widths/heights not divisible by 16.
                dst_w = (dst_w & !15).max(16);
                dst_h = (dst_h & !15).max(16);
                locked_canvas = Some((dst_w, dst_h));
                log::warn!("[kage] retrying the encoder at 16-aligned {dst_w}x{dst_h}");
                opened = ColorConverter::new(
                    &gfx.device,
                    &gfx.context,
                    gfx.src_width,
                    gfx.src_height,
                    gfx.src_format,
                    gfx.src_rotation,
                    dst_w,
                    dst_h,
                    cfg.target_fps,
                    low_impact,
                )
                .and_then(|c| {
                    converter = c;
                    open_gpu_encoder(&request(dst_w, dst_h), &others, &routes, other_gpu_inputs)
                });
            }
            // A GPU encoder that fails may only be busy, so the CPU takes over after a few tries.
            // Without any GPU encoder there is nothing to wait for.
            if let Err(e) = &opened {
                if matches!(e, RecorderError::NoEncoder) || startup_failures >= 3 {
                    log::warn!("[kage] no GPU encoder works ({e}); encoding on the CPU");
                    opened = HardwareEncoder::create_software(&request(dst_w, dst_h))
                        .map(|encoder| (encoder, EncoderRoute::Display));
                }
            }
            let (mut encoder, route) = match opened {
                Ok(o) => o,
                Err(e) => {
                    startup_failures += 1;
                    shared.set_state(EngineState::Recovering);
                    if startup_failures >= 5 {
                        shared.fail(format!("encoder: {e}"));
                    } else {
                        log::warn!("[kage] transient encoder init failure ({startup_failures}): {e}");
                    }
                    std::thread::sleep(Duration::from_millis(backoff_ms));
                    backoff_ms = (backoff_ms * 2).min(2_000);
                    continue 'outer;
                }
            };
            let on_other_gpu = matches!(route, EncoderRoute::Other(_));

            startup_failures = 0;
            *shared.encoder.write() = encoder.info.clone();
            *shared.dimensions.write() = encoder.dimensions();
            *fmt.lock() = Some(encoder.header.clone());
            *shared.last_error.write() = None;
            shared.set_state(EngineState::Buffering);
            backoff_ms = 40;

            let generation = shared.generation.load(Ordering::Acquire);
            let frame_interval = Duration::from_secs_f64(1.0 / cfg.target_fps.max(1) as f64);
            let frame_hns = HNS_PER_SECOND / cfg.target_fps.max(1) as i64;

            let mut next_deadline = Instant::now();
            let mut force_key = true;
            let mut was_gated = false;
            let mut has_converted_frame = false;
            let mut fps_window = Instant::now();
            let mut fps_frames = 0u32;
            let mut bad_windows = 0u32;
            let mut window_dropped = shared.dropped_frames.load(Ordering::Relaxed);
            let mut packet_batch: Vec<EncodedPacket> = Vec::with_capacity(8);

            let mut dupl_backoff_ms = 40u64;
            let mut dupl_next_retry = Instant::now();
            let mut dupl_lost_since: Option<Instant> = None;
            let mut dupl_created_at = Instant::now();
            let mut dupl_saw_real_frame = false;
            let mut last_present_at = Instant::now();
            let mut last_mode_check = Instant::now();
            let mut last_fg_hwnd = current_fg_hwnd();
            let mut fg_changed_at: Option<Instant> = None;
            let mut last_proactive_reacquire = Instant::now();
            let mut fs_stall_backoff_ms = FS_STALL_BACKOFF_INITIAL_MS;
            let mut consecutive_acquire_errors = 0u32;
            let mut consecutive_convert_errors = 0u32;
            let mut consecutive_encode_failures = 0u32;
            let mut frames_without_output = 0u32;

            loop {
                if shared.stop_requested.load(Ordering::Acquire) {
                    break 'outer;
                }

                if shared.force_device_reset.swap(false, Ordering::AcqRel) {
                    log::warn!("[kage] simulated device reset requested via IPC");
                    shared.device_resets.fetch_add(1, Ordering::Relaxed);
                    shared.generation.fetch_add(1, Ordering::AcqRel);
                    shared.set_state(EngineState::Recovering);
                    encoder.flush();
                    drop(encoder);
                    drop(converter);
                    if gfx.reacquire_duplication(cfg.monitor_index).is_err() {
                        std::thread::sleep(Duration::from_millis(backoff_ms));
                    }
                    continue 'outer;
                }

                let now = Instant::now();
                if now < next_deadline {
                    std::thread::sleep(next_deadline - now);
                }
                next_deadline += frame_interval;
                let after_frame = Instant::now();
                if after_frame >= next_deadline {
                    next_deadline = after_frame + frame_interval;
                    shared.dropped_frames.fetch_add(1, Ordering::Relaxed);
                }

                let cur_fg = current_fg_hwnd();
                let fg_just_changed = cur_fg != last_fg_hwnd;
                if fg_just_changed {
                    last_fg_hwnd = cur_fg;
                    fg_changed_at = Some(Instant::now());
                }

                let submit_start = Instant::now();
                let gated = shared.privacy_gate.load(Ordering::Acquire);
                let mut frame_ready = false;

                if gfx.duplication.is_none() {
                    let now_tick = Instant::now();
                    if now_tick >= dupl_next_retry {
                        match gfx.reacquire_duplication_same_device(cfg.monitor_index) {
                            ReacquireOutcome::Reacquired => {
                                log::info!(
                                    "[kage] DXGI duplication reacquired on existing device ({}x{})",
                                    gfx.src_width,
                                    gfx.src_height
                                );
                                dupl_lost_since = None;
                                dupl_backoff_ms = 40;
                                dupl_created_at = Instant::now();
                                dupl_saw_real_frame = false;
                                consecutive_acquire_errors = 0;
                                consecutive_convert_errors = 0;
                                fg_changed_at = None;
                                force_key = true;
                                shared.set_state(EngineState::Buffering);
                                *shared.last_error.write() = None;
                                if let Err(e) = converter.ensure_source(
                                    gfx.src_width,
                                    gfx.src_height,
                                    gfx.src_format,
                                    gfx.src_rotation,
                                ) {
                                    log::warn!("[kage] post-reacquire converter update failed: {e}");
                                }
                            }
                            ReacquireOutcome::TransientRetry(msg) => {
                                shared.set_state(EngineState::Recovering);
                                dupl_next_retry =
                                    now_tick + Duration::from_millis(dupl_backoff_ms);
                                dupl_backoff_ms = (dupl_backoff_ms * 2).min(250);
                                let lost_dur = dupl_lost_since
                                    .get_or_insert(now_tick)
                                    .elapsed();
                                if lost_dur >= Duration::from_secs(4) {
                                    log::warn!(
                                        "[kage] DXGI reacquire stalled for {:.1}s ({msg}); escalating to full device rebuild",
                                        lost_dur.as_secs_f32()
                                    );
                                    shared.device_resets.fetch_add(1, Ordering::Relaxed);
                                    shared.generation.fetch_add(1, Ordering::AcqRel);
                                    shared.set_state(EngineState::Recovering);
                                    encoder.flush();
                                    drop(encoder);
                                    drop(converter);
                                    drop(gfx);
                                    std::thread::sleep(Duration::from_millis(backoff_ms));
                                    continue 'outer;
                                }
                            }
                            ReacquireOutcome::NeedFullRebuild(msg) => {
                                log::warn!(
                                    "[kage] DXGI reacquire requires full device rebuild: {msg}"
                                );
                                shared.device_resets.fetch_add(1, Ordering::Relaxed);
                                shared.generation.fetch_add(1, Ordering::AcqRel);
                                shared.set_state(EngineState::Recovering);
                                encoder.flush();
                                drop(encoder);
                                drop(converter);
                                drop(gfx);
                                std::thread::sleep(Duration::from_millis(backoff_ms));
                                continue 'outer;
                            }
                        }
                    }

                    if gfx.duplication.is_none() {
                        if gated {
                            was_gated = true;
                        } else if has_converted_frame
                            && dupl_lost_since
                                .map(|t| t.elapsed() < Duration::from_millis(600))
                                .unwrap_or(false)
                        {
                            // Keep short mode transitions CFR-smooth on existing encoder.
                            frame_ready = true;
                        }
                    }
                }

                if gfx.duplication.is_some()
                    && (fg_just_changed || last_mode_check.elapsed() >= Duration::from_millis(1000))
                {
                    last_mode_check = Instant::now();
                    if let Err(e) = unsafe { gfx.device.GetDeviceRemovedReason() } {
                        log::warn!("[kage] device removed during health check: {}", hr(e));
                        shared.device_resets.fetch_add(1, Ordering::Relaxed);
                        shared.generation.fetch_add(1, Ordering::AcqRel);
                        shared.set_state(EngineState::Recovering);
                        encoder.flush();
                        drop(encoder);
                        drop(converter);
                        drop(gfx);
                        std::thread::sleep(Duration::from_millis(backoff_ms));
                        continue 'outer;
                    }

                    let factory_stale = unsafe { !gfx.factory.IsCurrent().as_bool() };
                    let mode_changed = query_display_mode(&gfx.device_name)
                        .map(|m| m != (gfx.mode_width, gfx.mode_height, gfx.mode_orientation))
                        .unwrap_or(false);
                    let never_got_first_frame =
                        !dupl_saw_real_frame && dupl_created_at.elapsed() >= Duration::from_millis(600);
                    let fg_stalled = fg_changed_at.is_some_and(|t| {
                        t.elapsed() >= Duration::from_millis(450) && last_present_at < t
                    });
                    let fs_stall_interval = Duration::from_millis(fs_stall_backoff_ms);
                    let fs_stalled = last_present_at.elapsed() >= fs_stall_interval
                        && last_proactive_reacquire.elapsed() >= fs_stall_interval
                        && is_foreground_fullscreen(&gfx.monitor_rect);

                    if factory_stale
                        || mode_changed
                        || never_got_first_frame
                        || fg_stalled
                        || fs_stalled
                    {
                        log::info!(
                            "[kage] proactive duplication refresh (factory_stale={factory_stale}, mode_changed={mode_changed}, first_frame_stall={never_got_first_frame}, fg_stalled={fg_stalled}, fs_stalled={fs_stalled})"
                        );
                        gfx.duplication = None;
                        dupl_lost_since = Some(Instant::now());
                        dupl_next_retry = Instant::now();
                        dupl_backoff_ms = 40;
                        last_proactive_reacquire = Instant::now();
                        if fs_stalled {
                            fs_stall_backoff_ms = next_fs_stall_backoff_ms(fs_stall_backoff_ms);
                        }
                        fg_changed_at = None;
                        shared.set_state(EngineState::Recovering);
                        continue;
                    }
                }

                if let Some(dupl) = gfx.duplication.as_ref() {
                    let timeout_ms = if !dupl_saw_real_frame { 16 } else { 0 };
                    let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                    let mut resource: Option<IDXGIResource> = None;

                    let acquire =
                        unsafe { dupl.AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource) };

                    match acquire {
                        Ok(()) => {
                            consecutive_acquire_errors = 0;
                            let has_image_update =
                                frame_info.LastPresentTime != 0 || frame_info.AccumulatedFrames > 0;
                            let mut convert_fatal = false;
                            let mut convert_need_reacquire = false;

                            if gated {
                                was_gated = true;
                            } else if has_image_update {
                                if let Some(res) = resource.take() {
                                    match res.cast::<ID3D11Texture2D>() {
                                        Ok(t) => match converter.convert(&t, gfx.src_rotation) {
                                            Ok(_) => {
                                                has_converted_frame = true;
                                                dupl_saw_real_frame = true;
                                                last_present_at = Instant::now();
                                                fs_stall_backoff_ms = FS_STALL_BACKOFF_INITIAL_MS;
                                                fg_changed_at = None;
                                                consecutive_convert_errors = 0;
                                                frame_ready = true;
                                            }
                                            Err(e) => {
                                                consecutive_convert_errors += 1;
                                                log::warn!("[kage] color convert failed ({consecutive_convert_errors}): {e}");
                                                shared.dropped_frames.fetch_add(1, Ordering::Relaxed);
                                                if unsafe { gfx.device.GetDeviceRemovedReason() }.is_err() {
                                                    convert_fatal = true;
                                                } else if consecutive_convert_errors >= 3 {
                                                    convert_need_reacquire = true;
                                                }
                                            }
                                        },
                                        Err(e) => {
                                            log::warn!("[kage] frame cast failed: {e}");
                                        }
                                    }
                                }
                            } else if has_converted_frame {
                                // Cursor-only desktop update: keep last presented video texture.
                                frame_ready = true;
                            }

                            // Release DXGI frame immediately after GPU blit so DXGI
                            // contract holds and we never retain an acquired texture.
                            let rel_res = unsafe { dupl.ReleaseFrame() };
                            if convert_fatal {
                                shared.device_resets.fetch_add(1, Ordering::Relaxed);
                                shared.generation.fetch_add(1, Ordering::AcqRel);
                                shared.set_state(EngineState::Recovering);
                                encoder.flush();
                                drop(encoder);
                                drop(converter);
                                drop(gfx);
                                std::thread::sleep(Duration::from_millis(backoff_ms));
                                continue 'outer;
                            }
                            if let Err(re) = rel_res {
                                if is_device_fatal(re.code()) {
                                    log::warn!("[kage] device lost during ReleaseFrame: {}", hr(re));
                                    shared.device_resets.fetch_add(1, Ordering::Relaxed);
                                    shared.generation.fetch_add(1, Ordering::AcqRel);
                                    shared.set_state(EngineState::Recovering);
                                    encoder.flush();
                                    drop(encoder);
                                    drop(converter);
                                    drop(gfx);
                                    std::thread::sleep(Duration::from_millis(backoff_ms));
                                    continue 'outer;
                                } else if is_duplication_lost(re.code()) {
                                    log::info!("[kage] duplication lost during ReleaseFrame: {}", hr(re));
                                    gfx.duplication = None;
                                    dupl_lost_since = Some(Instant::now());
                                    dupl_next_retry = Instant::now();
                                    dupl_backoff_ms = 40;
                                    shared.set_state(EngineState::Recovering);
                                }
                            } else if convert_need_reacquire {
                                gfx.duplication = None;
                                dupl_lost_since = Some(Instant::now());
                                dupl_next_retry = Instant::now();
                                dupl_backoff_ms = 40;
                                consecutive_convert_errors = 0;
                                shared.set_state(EngineState::Recovering);
                            }
                        }
                        Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                            consecutive_acquire_errors = 0;
                            if gated {
                                was_gated = true;
                            } else if has_converted_frame {
                                // Screen unchanged: reuse current NV12 texture directly without
                                // touching DXGI or issuing ReleaseFrame() when nothing was acquired.
                                frame_ready = true;
                            }
                        }
                        Err(e) if is_device_fatal(e.code()) => {
                            log::warn!("[kage] device lost during acquire: {}", hr(e));
                            shared.device_resets.fetch_add(1, Ordering::Relaxed);
                            shared.generation.fetch_add(1, Ordering::AcqRel);
                            shared.set_state(EngineState::Recovering);
                            encoder.flush();
                            drop(encoder);
                            drop(converter);
                            drop(gfx);
                            std::thread::sleep(Duration::from_millis(backoff_ms));
                            continue 'outer;
                        }
                        Err(e) if is_duplication_lost(e.code()) => {
                            log::info!("[kage] duplication lost during acquire ({}); reacquiring seamlessly", hr(e));
                            gfx.duplication = None;
                            dupl_lost_since = Some(Instant::now());
                            dupl_next_retry = Instant::now();
                            dupl_backoff_ms = 40;
                            shared.set_state(EngineState::Recovering);
                        }
                        Err(e) => {
                            consecutive_acquire_errors += 1;
                            log::warn!(
                                "[kage] acquire error ({consecutive_acquire_errors}): {}",
                                hr(e)
                            );
                            shared.dropped_frames.fetch_add(1, Ordering::Relaxed);
                            if consecutive_acquire_errors >= 5 {
                                gfx.duplication = None;
                                dupl_lost_since = Some(Instant::now());
                                dupl_next_retry = Instant::now();
                                dupl_backoff_ms = 40;
                                consecutive_acquire_errors = 0;
                                shared.set_state(EngineState::Recovering);
                            }
                            continue;
                        }
                    }
                }

                if frame_ready {
                    if was_gated {
                        force_key = true;
                        was_gated = false;
                    }
                    let want_rec_key = shared.force_key_record.load(Ordering::Acquire);
                    let need_key = force_key || want_rec_key;

                    let pts = clock.now_hns();
                    let submit_ns = submit_start.elapsed().as_nanos() as u64;
                    let encode_start = Instant::now();

                    packet_batch.clear();
                    let mut collect = |slice: &[u8], p_pts: i64, dur: i64, key: bool| {
                        packet_batch.push(EncodedPacket {
                            track: TrackKind::Video,
                            data: Arc::from(slice),
                            pts_hns: p_pts,
                            duration_hns: dur,
                            keyframe: key,
                            generation,
                        });
                    };

                    // Drain finished outputs first so a full output queue never
                    // prevents the MFT from requesting this frame.
                    let mut drain_err = false;
                    if let Err(e) = encoder.drain(&mut collect) {
                        drain_err = true;
                        if !shared.stop_requested.load(Ordering::Acquire) {
                            log::warn!("[kage] encoder drain failed: {e}");
                        }
                    }

                    let mut submit_err = false;
                    let accepted = match encoder.submit(
                        converter.current_nv12(),
                        pts,
                        frame_hns,
                        need_key,
                    ) {
                        Ok(true) => {
                            force_key = false;
                            if want_rec_key {
                                shared.force_key_record.store(false, Ordering::Release);
                            }
                            true
                        }
                        Ok(false) => false,
                        Err(e) => {
                            submit_err = true;
                            log::warn!("[kage] encoder submit failed: {e}");
                            false
                        }
                    };

                    if accepted {
                        shared.frames_encoded.fetch_add(1, Ordering::Relaxed);
                        fps_frames += 1;
                    } else {
                        shared.dropped_frames.fetch_add(1, Ordering::Relaxed);
                    }

                    if let Err(e) = encoder.drain(&mut collect) {
                        drain_err = true;
                        if !shared.stop_requested.load(Ordering::Acquire) {
                            log::warn!("[kage] encoder drain failed: {e}");
                        }
                    }

                    if accepted || !packet_batch.is_empty() {
                        consecutive_encode_failures = 0;
                    } else if submit_err || drain_err {
                        consecutive_encode_failures = consecutive_encode_failures.saturating_add(10);
                    } else {
                        consecutive_encode_failures = consecutive_encode_failures.saturating_add(1);
                    }

                    if !packet_batch.is_empty() {
                        frames_without_output = 0;
                    } else if accepted {
                        frames_without_output += 1;
                    }
                    // Another GPU's encoder can take frames and still never return any video.
                    let silent = on_other_gpu && frames_without_output >= 120;

                    if silent || consecutive_encode_failures >= 60 {
                        // An encoder that opened but never works may still take plain memory.
                        match encoder.input {
                            Some(EncoderInput::Texture) => other_gpu_inputs = &[EncoderInput::Memory],
                            Some(EncoderInput::Memory) => other_gpu_failed = true,
                            None => {}
                        }
                        log::warn!(
                            "[kage] encoder stalled ({consecutive_encode_failures} failures, {frames_without_output} frames without output); rebuilding capture pipeline"
                        );
                        shared.device_resets.fetch_add(1, Ordering::Relaxed);
                        shared.generation.fetch_add(1, Ordering::AcqRel);
                        shared.set_state(EngineState::Recovering);
                        encoder.flush();
                        drop(encoder);
                        drop(converter);
                        drop(gfx);
                        std::thread::sleep(Duration::from_millis(backoff_ms));
                        continue 'outer;
                    }

                    if !packet_batch.is_empty() {
                        let use_ring = shared.ring_enabled.load(Ordering::Acquire);
                        let direct_sender = shared.direct_tx.lock().clone();
                        if let Some(tx) = direct_sender.as_ref() {
                            for pkt in &packet_batch {
                                match tx.try_send(pkt.clone()) {
                                    Ok(()) => {}
                                    Err(std::sync::mpsc::TrySendError::Full(_)) => {
                                        shared.dropped_frames.fetch_add(1, Ordering::Relaxed);
                                        shared.force_key_record.store(true, Ordering::Release);
                                    }
                                    Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                                        *shared.direct_tx.lock() = None;
                                        break;
                                    }
                                }
                            }
                        }
                        if use_ring {
                            shared.ring.lock().push_batch(&mut packet_batch);
                        } else {
                            packet_batch.clear();
                        }
                    }

                    shared
                        .encode_ns_total
                        .fetch_add(encode_start.elapsed().as_nanos() as u64, Ordering::Relaxed);
                    shared.submit_ns_total.fetch_add(submit_ns, Ordering::Relaxed);
                }

                if fps_window.elapsed() >= Duration::from_millis(500) {
                    *shared.capture_fps.write() =
                        fps_frames as f32 / fps_window.elapsed().as_secs_f32();
                    let dropped = shared.dropped_frames.load(Ordering::Relaxed);
                    let lost = dropped - window_dropped;
                    window_dropped = dropped;
                    bad_windows = next_bad_windows(bad_windows, lost, fps_frames);
                    fps_frames = 0;
                    fps_window = Instant::now();

                    // Changing GPU restarts the video stream, so it waits for a recording to end.
                    if on_other_gpu
                        && bad_windows >= OTHER_GPU_BAD_WINDOWS
                        && !shared.recording_active.load(Ordering::Acquire)
                    {
                        log::warn!(
                            "[kage] {} loses frames; encoding goes back to the display GPU",
                            encoder.info.adapter_name
                        );
                        other_gpu_failed = true;
                        shared.generation.fetch_add(1, Ordering::AcqRel);
                        shared.set_state(EngineState::Recovering);
                        encoder.flush();
                        drop(encoder);
                        drop(converter);
                        drop(gfx);
                        continue 'outer;
                    }
                }
            }
        }

        shared.set_state(EngineState::Idle);
        shared.running.store(false, Ordering::Release);
    }
}

// Cross-platform / simulation implementation

#[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
mod sim {
    use super::*;

    pub(super) fn free_disk_bytes(_path: &Path) -> Option<u64> {
        Some(64 * 1024 * 1024 * 1024)
    }

    pub(super) fn rss_bytes() -> u64 {
        18 * 1024 * 1024
    }

    pub(super) fn boost_thread(_performance_mode: bool) {}

    pub(super) fn mux(
        path: &Path,
        header: &VideoFormatHeader,
        video: &[EncodedPacket],
        _audio: &[EncodedPacket],
        _audio_mic: &[EncodedPacket],
    ) -> RResult<()> {
        let mut bytes = Vec::with_capacity(1024 + video.len() * 32);
        bytes.extend_from_slice(&[
            0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00,
            0x02, 0x00, b'i', b's', b'o', b'm', b'i', b's', b'o', b'2',
        ]);
        bytes.extend_from_slice(&header.sequence_header);
        for p in video {
            bytes.extend_from_slice(&p.data);
        }
        std::fs::write(path, bytes)?;
        Ok(())
    }

    struct SimWriterGuard(Arc<SharedState>);
    impl Drop for SimWriterGuard {
        fn drop(&mut self) {
            *self.0.direct_tx.lock() = None;
            self.0.recording_active.store(false, Ordering::Release);
            *self.0.recording_started_at.lock() = None;
            *self.0.recording_path.write() = None;
        }
    }

    pub(super) fn run_direct_writer(
        path: &Path,
        header: &VideoFormatHeader,
        rx: mpsc::Receiver<EncodedPacket>,
        rec_bytes: Arc<AtomicU64>,
        include_audio: bool,
        _include_audio_mic: bool,
        shared: Arc<SharedState>,
    ) -> RResult<(f32, u64, bool)> {
        let _guard = SimWriterGuard(shared);
        let mut out = Vec::with_capacity(4096);
        out.extend_from_slice(&[
            0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00,
            0x02, 0x00, b'i', b's', b'o', b'm', b'i', b's', b'o', b'2',
        ]);
        out.extend_from_slice(&header.sequence_header);

        let mut base_pts: Option<i64> = None;
        let mut last_end = 0i64;
        let mut wrote_audio = false;

        while let Ok(pkt) = rx.recv() {
            if base_pts.is_none() {
                if pkt.track == TrackKind::Video && pkt.keyframe {
                    base_pts = Some(pkt.pts_hns);
                    last_end = pkt.duration_hns;
                    out.extend_from_slice(&pkt.data);
                    rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
                }
                continue;
            }
            let bp = base_pts.unwrap();
            if pkt.track == TrackKind::Video {
                last_end = last_end.max((pkt.pts_hns - bp).max(0) + pkt.duration_hns);
            } else if include_audio {
                wrote_audio = true;
            }
            out.extend_from_slice(&pkt.data);
            rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
        }

        if base_pts.is_none() {
            return Err(RecorderError::Other(
                "recording stopped before a keyframe was captured".into(),
            ));
        }

        std::fs::write(path, &out)?;
        let size_bytes = out.len() as u64;
        let dur = (last_end as f64 / HNS_PER_SECOND as f64) as f32;
        Ok((dur, size_bytes, wrote_audio))
    }

    pub(super) fn capture_loop(
        shared: Arc<SharedState>,
        cfg: RecorderConfig,
        fmt: Arc<Mutex<Option<VideoFormatHeader>>>,
        _clock: Arc<super::QpcClock>,
    ) {
        let (w, h) = compute_canvas_dimensions(1920, 1080, cfg.width, cfg.height, cfg.max_height);

        *shared.encoder.write() = EncoderInfo {
            vendor: EncoderVendor::MediaFoundationSoftware,
            friendly_name: "Synthetic pipeline (headless-sim)".into(),
            codec: cfg.codec.as_str().into(),
            hardware: false,
            adapter_name: "Virtual Adapter".into(),
            dedicated_vram_mb: 0,
        };
        *shared.dimensions.write() = (w, h);
        *fmt.lock() = Some(VideoFormatHeader {
            width: w,
            height: h,
            fps_num: cfg.target_fps,
            fps_den: 1,
            bitrate: cfg.bitrate_kbps * 1000,
            profile: 100,
            codec: 0,
            sequence_header: vec![0, 0, 0, 1, 0x67, 0x64, 0x00, 0x2A],
        });
        shared.set_state(EngineState::Buffering);

        let frame_hns = HNS_PER_SECOND / cfg.target_fps.max(1) as i64;
        let bytes_per_frame =
            (cfg.bitrate_kbps as usize * 1000 / 8) / cfg.target_fps.max(1) as usize;
        let interval = Duration::from_secs_f64(1.0 / cfg.target_fps.max(1) as f64);
        let mut pts = 0i64;
        let mut n = 0u64;
        let mut was_gated = false;
        let generation = shared.generation.load(Ordering::Acquire);
        let start = Instant::now();

        while !shared.stop_requested.load(Ordering::Acquire) {
            if shared.privacy_gate.load(Ordering::Acquire) {
                was_gated = true;
                std::thread::sleep(interval);
                continue;
            }
            if was_gated {
                was_gated = false;
                n = 0;
            }
            let want_rec_key = shared.force_key_record.swap(false, Ordering::AcqRel);
            let key = want_rec_key || (n % cfg.target_fps.max(1) as u64 == 0);
            let size = if key {
                bytes_per_frame * 6
            } else {
                bytes_per_frame
            };
            let pkt = EncodedPacket {
                track: TrackKind::Video,
                data: Arc::from(vec![(n % 251) as u8; size.max(64)].into_boxed_slice()),
                pts_hns: pts,
                duration_hns: frame_hns,
                keyframe: key,
                generation,
            };

            let use_ring = shared.ring_enabled.load(Ordering::Acquire);
            let direct_sender = shared.direct_tx.lock().clone();
            if let Some(tx) = direct_sender.as_ref() {
                if use_ring {
                    let _ = tx.try_send(pkt.clone());
                } else {
                    let _ = tx.try_send(pkt);
                    shared.frames_encoded.fetch_add(1, Ordering::Relaxed);
                    pts += frame_hns;
                    n += 1;
                    if n % 30 == 0 {
                        *shared.capture_fps.write() =
                            n as f32 / start.elapsed().as_secs_f32().max(0.001);
                    }
                    std::thread::sleep(interval);
                    continue;
                }
            }
            if use_ring {
                shared.ring.lock().push(pkt);
            }

            shared.frames_encoded.fetch_add(1, Ordering::Relaxed);
            shared
                .encode_ns_total
                .fetch_add(1_400_000, Ordering::Relaxed);
            shared.submit_ns_total.fetch_add(300_000, Ordering::Relaxed);
            pts += frame_hns;
            n += 1;
            if n % 30 == 0 {
                *shared.capture_fps.write() =
                    n as f32 / start.elapsed().as_secs_f32().max(0.001);
            }
            std::thread::sleep(interval);
        }

        shared.set_state(EngineState::Idle);
        shared.running.store(false, Ordering::Release);
    }
}

// macOS ScreenCaptureKit + VideoToolbox implementation

#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
pub(crate) mod mac {
    use super::*;
    use crate::media::macos_ffi::{
        MacMp4Writer, MacVideoCallbacks, MacVideoConfig, MacVideoHandle,
    };

    pub(crate) fn mux(
        path: &Path,
        header: &VideoFormatHeader,
        video: &[EncodedPacket],
        audio: &[EncodedPacket],
        audio_mic: &[EncodedPacket],
    ) -> RResult<()> {
        if video.is_empty() {
            return Err(RecorderError::EmptyBuffer);
        }

        let base_pts = video.first().map(|p| p.pts_hns).unwrap_or(0);
        let mut vi = 0usize;
        let mut ai = 0usize;
        let mut mi = 0usize;
        while ai < audio.len() && audio[ai].pts_hns < base_pts {
            ai += 1;
        }
        while mi < audio_mic.len() && audio_mic[mi].pts_hns < base_pts {
            mi += 1;
        }

        let has_audio = ai < audio.len();
        let has_mic = mi < audio_mic.len();
        let mut writer = MacMp4Writer::open(path, header, has_audio, has_mic, false)?;

        loop {
            while has_audio && ai < audio.len() && audio[ai].pts_hns < base_pts {
                ai += 1;
            }
            while has_mic && mi < audio_mic.len() && audio_mic[mi].pts_hns < base_pts {
                mi += 1;
            }
            let v_pts = video.get(vi).map(|p| (p.pts_hns - base_pts).max(0));
            let a_pts = if has_audio {
                audio.get(ai).map(|p| p.pts_hns - base_pts)
            } else {
                None
            };
            let m_pts = if has_mic {
                audio_mic.get(mi).map(|p| p.pts_hns - base_pts)
            } else {
                None
            };

            if v_pts.is_none() && a_pts.is_none() && m_pts.is_none() {
                break;
            }

            let wait_start = Instant::now();
            let pick = loop {
                let ready_next = [
                    v_pts.filter(|_| writer.is_ready(0)).map(|t| (t, 0u8)),
                    a_pts.filter(|_| writer.is_ready(1)).map(|t| (t, 1u8)),
                    m_pts.filter(|_| writer.is_ready(2)).map(|t| (t, 2u8)),
                ]
                .into_iter()
                .flatten()
                .min();
                if let Some((_, p)) = ready_next {
                    break p;
                }
                if wait_start.elapsed() >= Duration::from_secs(10) {
                    let (_, p) = [
                        v_pts.map(|t| (t, 0u8)),
                        a_pts.map(|t| (t, 1u8)),
                        m_pts.map(|t| (t, 2u8)),
                    ]
                    .into_iter()
                    .flatten()
                    .min()
                    .unwrap();
                    break p;
                }
                std::thread::sleep(Duration::from_millis(2));
            };
            match pick {
                0 => {
                    let pkt = &video[vi];
                    vi += 1;
                    let t = (pkt.pts_hns - base_pts).max(0);
                    writer.append_video(&pkt.data, t, pkt.duration_hns, pkt.keyframe)?;
                    if vi == video.len() {
                        writer.end_track(0);
                    }
                }
                1 => {
                    let pkt = &audio[ai];
                    ai += 1;
                    let t = pkt.pts_hns - base_pts;
                    writer.append_audio(1, &pkt.data, t, pkt.duration_hns)?;
                    if ai == audio.len() {
                        writer.end_track(1);
                    }
                }
                _ => {
                    let pkt = &audio_mic[mi];
                    mi += 1;
                    let t = pkt.pts_hns - base_pts;
                    writer.append_audio(2, &pkt.data, t, pkt.duration_hns)?;
                    if mi == audio_mic.len() {
                        writer.end_track(2);
                    }
                }
            }
        }

        writer.finish()
    }

    struct DirectWriterGuard(Arc<SharedState>);
    impl Drop for DirectWriterGuard {
        fn drop(&mut self) {
            *self.0.direct_tx.lock() = None;
            self.0.recording_active.store(false, Ordering::Release);
            *self.0.recording_started_at.lock() = None;
            *self.0.recording_path.write() = None;
        }
    }

    /// Streams encoded H.264/HEVC + AAC packets straight to an MP4 on disk
    /// (`Option/Alt + R`), holding zero history in RAM. Waits for the first
    /// video keyframe before opening the `AVAssetWriter` timeline.
    pub(super) fn run_direct_writer(
        path: &Path,
        header: &VideoFormatHeader,
        rx: mpsc::Receiver<EncodedPacket>,
        rec_bytes: Arc<AtomicU64>,
        include_audio: bool,
        include_audio_mic: bool,
        shared: Arc<SharedState>,
    ) -> RResult<(f32, u64, bool)> {
        let _guard = DirectWriterGuard(Arc::clone(&shared));
        let mut writer: Option<MacMp4Writer> = None;
        let mut base_pts: Option<i64> = None;
        let mut expected_gen: Option<u32> = None;
        let mut last_pts_end: i64 = 0;
        let mut wrote_audio = false;
        let mut buffered_audio: VecDeque<EncodedPacket> = VecDeque::with_capacity(128);
        let mut buffered_audio_mic: VecDeque<EncodedPacket> = VecDeque::with_capacity(128);
        let mut last_free_check = Instant::now();
        let mut write_err: Option<RecorderError> = None;

        while let Ok(pkt) = rx.recv() {
            if base_pts.is_none() {
                match pkt.track {
                    TrackKind::Video if pkt.keyframe => {
                        let bp = pkt.pts_hns;
                        base_pts = Some(bp);
                        expected_gen = Some(pkt.generation);
                        let mut w = MacMp4Writer::open(
                            path,
                            header,
                            include_audio,
                            include_audio_mic,
                            true,
                        )?;
                        if include_audio {
                            for ap in buffered_audio.drain(..) {
                                if ap.generation == pkt.generation
                                    && ap.pts_hns + ap.duration_hns >= bp
                                {
                                    let t = (ap.pts_hns - bp).max(0);
                                    w.append_audio(1, &ap.data, t, ap.duration_hns)?;
                                    rec_bytes.fetch_add(ap.data.len() as u64, Ordering::Relaxed);
                                    wrote_audio = true;
                                }
                            }
                        } else {
                            buffered_audio.clear();
                        }
                        if include_audio_mic {
                            for mp in buffered_audio_mic.drain(..) {
                                if mp.generation == pkt.generation
                                    && mp.pts_hns + mp.duration_hns >= bp
                                {
                                    let t = (mp.pts_hns - bp).max(0);
                                    w.append_audio(2, &mp.data, t, mp.duration_hns)?;
                                    rec_bytes.fetch_add(mp.data.len() as u64, Ordering::Relaxed);
                                    wrote_audio = true;
                                }
                            }
                        } else {
                            buffered_audio_mic.clear();
                        }
                        w.append_video(&pkt.data, 0, pkt.duration_hns, true)?;
                        rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
                        last_pts_end = pkt.duration_hns.max(0);
                        writer = Some(w);
                    }
                    TrackKind::Audio if include_audio => {
                        if buffered_audio.len() >= 128 {
                            buffered_audio.pop_front();
                        }
                        buffered_audio.push_back(pkt);
                    }
                    TrackKind::AudioMic if include_audio_mic => {
                        if buffered_audio_mic.len() >= 128 {
                            buffered_audio_mic.pop_front();
                        }
                        buffered_audio_mic.push_back(pkt);
                    }
                    _ => {}
                }
                continue;
            }

            if last_free_check.elapsed() >= Duration::from_secs(2) {
                last_free_check = Instant::now();
                if let Some(free) = free_disk_bytes(path) {
                    if free < 32 * 1024 * 1024 {
                        *shared.last_error.write() = Some(
                            "Low disk space (< 32 MB free): finalized recording early.".into(),
                        );
                        break;
                    }
                }
            }

            let bp = base_pts.unwrap();
            if expected_gen != Some(pkt.generation) {
                break;
            }

            if let Some(w) = writer.as_mut() {
                let res = match pkt.track {
                    TrackKind::Video => {
                        let rel = (pkt.pts_hns - bp).max(0);
                        last_pts_end = last_pts_end.max(rel + pkt.duration_hns);
                        rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
                        w.append_video(&pkt.data, rel, pkt.duration_hns, pkt.keyframe)
                    }
                    TrackKind::Audio => {
                        if include_audio && pkt.pts_hns + pkt.duration_hns >= bp {
                            let rel = (pkt.pts_hns - bp).max(0);
                            rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
                            wrote_audio = true;
                            w.append_audio(1, &pkt.data, rel, pkt.duration_hns)
                        } else {
                            Ok(())
                        }
                    }
                    TrackKind::AudioMic => {
                        if include_audio_mic && pkt.pts_hns + pkt.duration_hns >= bp {
                            let rel = (pkt.pts_hns - bp).max(0);
                            rec_bytes.fetch_add(pkt.data.len() as u64, Ordering::Relaxed);
                            wrote_audio = true;
                            w.append_audio(2, &pkt.data, rel, pkt.duration_hns)
                        } else {
                            Ok(())
                        }
                    }
                };
                if let Err(e) = res {
                    write_err = Some(e);
                    break;
                }
            }
        }

        if let Some(w) = writer {
            let fin_res = w.finish();
            let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            let dur = (last_pts_end as f64 / HNS_PER_SECOND as f64) as f32;
            if let Some(e) = write_err {
                if fin_res.is_ok() && size_bytes > 0 {
                    *shared.last_error.write() = Some(format!(
                        "Recording stopped early due to write error ({e}); partial clip saved."
                    ));
                    return Ok((dur, size_bytes, wrote_audio));
                }
                return Err(e);
            }
            fin_res?;
            Ok((dur, size_bytes, wrote_audio))
        } else {
            Err(RecorderError::Other(
                "recording stopped before a keyframe was captured".into(),
            ))
        }
    }

    #[cfg(test)]
    pub(crate) fn test_run_direct_writer(
        path: &Path,
        header: &VideoFormatHeader,
        packets: Vec<EncodedPacket>,
        include_audio: bool,
        include_audio_mic: bool,
    ) -> RResult<(f32, u64, bool)> {
        let cfg = RecorderConfig::default();
        let shared = Arc::new(SharedState::new(&cfg));
        let (tx, rx) = mpsc::sync_channel::<EncodedPacket>(packets.len().max(16));
        *shared.direct_tx.lock() = Some(tx.clone());
        shared.recording_active.store(true, Ordering::Release);
        *shared.recording_started_at.lock() = Some(Instant::now());
        *shared.recording_path.write() = Some(path.to_string_lossy().to_string());
        let rec_bytes = Arc::clone(&shared.recording_bytes);
        rec_bytes.store(0, Ordering::Release);

        let sender_shared = Arc::clone(&shared);
        let sender = std::thread::spawn(move || {
            for pkt in packets {
                if tx.send(pkt).is_err() {
                    break;
                }
            }
            drop(tx);
            *sender_shared.direct_tx.lock() = None;
        });

        let res = run_direct_writer(
            path,
            header,
            rx,
            Arc::clone(&rec_bytes),
            include_audio,
            include_audio_mic,
            Arc::clone(&shared),
        );
        let _ = sender.join();

        assert!(shared.direct_tx.lock().is_none());
        assert!(!shared.recording_active.load(Ordering::Acquire));
        assert!(shared.recording_started_at.lock().is_none());
        assert!(shared.recording_path.read().is_none());
        assert!(rec_bytes.load(Ordering::Relaxed) > 0);
        res
    }

    pub(super) fn boost_thread(performance_mode: bool) {
        let qos = if performance_mode {
            libc::qos_class_t::QOS_CLASS_DEFAULT
        } else {
            libc::qos_class_t::QOS_CLASS_USER_INITIATED
        };
        unsafe {
            let _ = libc::pthread_set_qos_class_self_np(qos, 0);
        }
    }

    #[cfg(test)]
    pub(crate) fn test_encode_synthetic_nv12(
        codec: Codec,
        width: u32,
        height: u32,
        bitrate_kbps: u32,
        fps: u32,
        force_key: bool,
    ) -> RResult<(Vec<u8>, Vec<u8>, bool)> {
        let codec_id = match codec {
            Codec::H264 => 0,
            Codec::Hevc => 1,
        };
        crate::media::macos_ffi::vt_test_encode_nv12(
            codec_id,
            width,
            height,
            bitrate_kbps,
            fps,
            force_key,
        )
        .map_err(RecorderError::Other)
    }

    fn is_permanent_capture_error(msg: &str) -> bool {
        let lower = msg.to_ascii_lowercase();
        lower.contains("does not exist")
            || lower.contains("permission")
            || lower.contains("denied")
            || lower.contains("declined")
    }

    pub(super) struct RecoveryState {
        pub(super) startup_failures: u32,
        pub(super) backoff_ms: u64,
    }

    impl RecoveryState {
        pub(super) fn new() -> Self {
            Self {
                startup_failures: 0,
                backoff_ms: 40,
            }
        }

        pub(super) fn reset_if_header_received(&mut self, got_header: &AtomicBool) {
            if got_header.swap(false, Ordering::AcqRel) {
                self.startup_failures = 0;
                self.backoff_ms = 40;
            }
        }

        /// Records a startup or fatal stream failure, returning `Some(delay_ms)` to
        /// retry with backoff or `None` when retries are exhausted / error is permanent.
        pub(super) fn record_failure(&mut self, msg: &str) -> Option<u64> {
            self.startup_failures += 1;
            if is_permanent_capture_error(msg) || self.startup_failures >= 5 {
                None
            } else {
                let delay = self.backoff_ms;
                self.backoff_ms = (self.backoff_ms * 2).min(2_000);
                Some(delay)
            }
        }
    }

    pub(super) struct MacVideoSink {
        pub(super) shared: Arc<SharedState>,
        pub(super) fmt: Arc<Mutex<Option<VideoFormatHeader>>>,
        pub(super) clock: Arc<super::QpcClock>,
        pub(super) adapter_name: String,
        pub(super) codec_name: String,
        pub(super) generation: u32,
        pub(super) fps_frames: Arc<AtomicU32>,
        pub(super) last_pts_hns: Mutex<i64>,
        pub(super) got_header: AtomicBool,
        pub(super) runtime_error: Mutex<Option<(String, bool)>>,
    }

    impl MacVideoSink {
        fn try_send_direct(&self, tx: &SyncSender<EncodedPacket>, pkt: EncodedPacket) {
            match tx.try_send(pkt) {
                Ok(()) => {}
                Err(std::sync::mpsc::TrySendError::Full(_)) => {
                    self.shared.dropped_frames.fetch_add(1, Ordering::Relaxed);
                    self.shared.force_key_record.store(true, Ordering::Release);
                }
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                    *self.shared.direct_tx.lock() = None;
                }
            }
        }
    }

    impl MacVideoCallbacks for MacVideoSink {
        fn on_header(&self, header: VideoFormatHeader, hardware: bool) {
            let friendly = if hardware {
                format!("Apple VideoToolbox ({}, hardware)", self.codec_name)
            } else {
                format!("Apple VideoToolbox ({}, software)", self.codec_name)
            };
            *self.shared.encoder.write() = EncoderInfo {
                vendor: EncoderVendor::AppleVideoToolbox,
                friendly_name: friendly,
                codec: self.codec_name.clone(),
                hardware,
                adapter_name: self.adapter_name.clone(),
                dedicated_vram_mb: 0,
            };
            *self.shared.dimensions.write() = (header.width, header.height);
            *self.fmt.lock() = Some(header);
            *self.shared.last_error.write() = None;
            self.got_header.store(true, Ordering::Release);
            self.shared.set_state(EngineState::Buffering);
        }

        fn on_packet(
            &self,
            data: &[u8],
            raw_pts_hns: i64,
            duration_hns: i64,
            keyframe: bool,
            encode_ns: u64,
        ) {
            if data.is_empty() || self.shared.privacy_gate.load(Ordering::Acquire) {
                return;
            }
            let pts_hns = {
                let mut last = self.last_pts_hns.lock();
                let mapped = self.clock.to_hns(raw_pts_hns).max(0);
                let monotonic = if *last >= 0 && mapped <= *last {
                    *last + 1
                } else {
                    mapped
                };
                *last = monotonic;
                monotonic
            };
            let pkt = EncodedPacket {
                track: TrackKind::Video,
                data: Arc::from(data),
                pts_hns,
                duration_hns: duration_hns.max(1),
                keyframe,
                generation: self.generation,
            };

            let use_ring = self.shared.ring_enabled.load(Ordering::Acquire);
            let direct_sender = self.shared.direct_tx.lock().clone();
            if use_ring {
                if let Some(tx) = direct_sender.as_ref() {
                    self.try_send_direct(tx, pkt.clone());
                }
                self.shared.ring.lock().push(pkt);
            } else if let Some(tx) = direct_sender.as_ref() {
                self.try_send_direct(tx, pkt);
            }
            self.shared.frames_encoded.fetch_add(1, Ordering::Relaxed);
            self.shared
                .encode_ns_total
                .fetch_add(encode_ns, Ordering::Relaxed);
            self.fps_frames.fetch_add(1, Ordering::Relaxed);
        }

        fn on_error(&self, message: &str, fatal: bool) {
            if fatal {
                *self.runtime_error.lock() = Some((message.to_string(), true));
            } else {
                log::warn!("[kage::macos] {message}");
                self.shared.dropped_frames.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub(super) fn capture_loop(
        shared: Arc<SharedState>,
        mut cfg: RecorderConfig,
        fmt: Arc<Mutex<Option<VideoFormatHeader>>>,
        clock: Arc<super::QpcClock>,
    ) {
        let mut recovery = RecoveryState::new();

        'outer: while !shared.stop_requested.load(Ordering::Acquire) {
            let monitors = crate::media::macos_ffi::enumerate_monitors();
            let Some(mon) = monitors.get(cfg.monitor_index as usize).cloned() else {
                let err = RecorderError::NoSuchMonitor(cfg.monitor_index).to_string();
                shared.fail(err);
                break 'outer;
            };

            let integrated_gpu = is_integrated_gpu(&mon.adapter, 0);
            *shared.integrated_gpu.write() = integrated_gpu;
            *shared.display_adapter.write() = (mon.adapter.clone(), 0);
            if integrated_gpu && cfg.performance_mode {
                cfg.target_fps = cfg.target_fps.min(30);
                cfg.max_height = if cfg.max_height == 0 {
                    720
                } else {
                    cfg.max_height.min(720)
                };
                cfg.bitrate_kbps = cfg.bitrate_kbps.min(6_000);
            }
            *shared.effective_target_fps.write() = cfg.target_fps;
            *shared.effective_bitrate_kbps.write() = cfg.bitrate_kbps;

            let (dst_w, dst_h) = compute_canvas_dimensions(
                mon.width,
                mon.height,
                cfg.width,
                cfg.height,
                cfg.max_height,
            );
            *shared.dimensions.write() = (dst_w, dst_h);

            let generation = shared.generation.load(Ordering::Acquire);
            let fps_frames = Arc::new(AtomicU32::new(0));
            let sink = Arc::new(MacVideoSink {
                shared: Arc::clone(&shared),
                fmt: Arc::clone(&fmt),
                clock: Arc::clone(&clock),
                adapter_name: mon.adapter.clone(),
                codec_name: cfg.codec.as_str().to_string(),
                generation,
                fps_frames: Arc::clone(&fps_frames),
                last_pts_hns: Mutex::new(-1),
                got_header: AtomicBool::new(false),
                runtime_error: Mutex::new(None),
            });

            let video_cfg = MacVideoConfig {
                monitor_index: cfg.monitor_index,
                width: dst_w,
                height: dst_h,
                max_height: cfg.max_height,
                target_fps: cfg.target_fps.max(1),
                bitrate_kbps: cfg.bitrate_kbps.max(100),
                codec: match cfg.codec {
                    Codec::H264 => 0,
                    Codec::Hevc => 1,
                },
                performance_mode: cfg.performance_mode,
                captures_audio: false,
            };

            let handle = match MacVideoHandle::start(&video_cfg, sink.clone()) {
                Ok(h) => h,
                Err(msg) => {
                    let Some(delay_ms) = recovery.record_failure(&msg) else {
                        shared.fail(msg);
                        break 'outer;
                    };
                    log::warn!(
                        "[kage::macos] transient capture init failure ({}): {msg}",
                        recovery.startup_failures
                    );
                    shared.set_state(EngineState::Recovering);
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    continue 'outer;
                }
            };

            let mut prev_gated = shared.privacy_gate.load(Ordering::Acquire);
            handle.set_privacy(prev_gated);
            let mut fps_window = Instant::now();

            while !shared.stop_requested.load(Ordering::Acquire) {
                if shared.force_device_reset.swap(false, Ordering::AcqRel) {
                    log::warn!("[kage::macos] simulated device reset requested via IPC");
                    shared.device_resets.fetch_add(1, Ordering::Relaxed);
                    shared.generation.fetch_add(1, Ordering::AcqRel);
                    shared.set_state(EngineState::Recovering);
                    drop(handle);
                    std::thread::sleep(Duration::from_millis(40));
                    continue 'outer;
                }

                if let Some((err_msg, fatal)) = sink.runtime_error.lock().take() {
                    if fatal {
                        let Some(delay_ms) = recovery.record_failure(&err_msg) else {
                            shared.fail(err_msg);
                            drop(handle);
                            break 'outer;
                        };
                        log::warn!(
                            "[kage::macos] stream error ({}): {err_msg}",
                            recovery.startup_failures
                        );
                        shared.device_resets.fetch_add(1, Ordering::Relaxed);
                        shared.generation.fetch_add(1, Ordering::AcqRel);
                        shared.set_state(EngineState::Recovering);
                        drop(handle);
                        std::thread::sleep(Duration::from_millis(delay_ms));
                        continue 'outer;
                    }
                }

                recovery.reset_if_header_received(&sink.got_header);

                let gated = shared.privacy_gate.load(Ordering::Acquire);
                if gated != prev_gated {
                    handle.set_privacy(gated);
                    prev_gated = gated;
                }

                if !gated
                    && shared.direct_tx.lock().is_some()
                    && shared.force_key_record.swap(false, Ordering::AcqRel)
                {
                    handle.request_keyframe();
                }

                if fps_window.elapsed() >= Duration::from_millis(500) {
                    let count = fps_frames.swap(0, Ordering::Relaxed);
                    *shared.capture_fps.write() =
                        count as f32 / fps_window.elapsed().as_secs_f32().max(0.001);
                    fps_window = Instant::now();
                }

                std::thread::sleep(Duration::from_millis(15));
            }

            drop(handle);
            break 'outer;
        }

        if !matches!(*shared.state.read(), EngineState::Error) {
            shared.set_state(EngineState::Idle);
        }
        shared.running.store(false, Ordering::Release);
    }
}

// Platform dispatch

#[cfg(all(windows, not(feature = "headless-sim")))]
use win as platform;
#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
use mac as platform;
#[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
use sim as platform;

fn capture_thread_main(
    shared: Arc<SharedState>,
    cfg: RecorderConfig,
    fmt: Arc<Mutex<Option<VideoFormatHeader>>>,
    clock: Arc<QpcClock>,
) {
    platform::capture_loop(shared, cfg, fmt, clock);
}

fn mux_packets_to_mp4(
    path: &Path,
    header: &VideoFormatHeader,
    video: &[EncodedPacket],
    audio: &[EncodedPacket],
    audio_mic: &[EncodedPacket],
) -> RResult<()> {
    platform::mux(path, header, video, audio, audio_mic)
}

#[cfg(all(windows, not(feature = "headless-sim")))]
pub(crate) fn count_refused_displays() -> u32 {
    win::count_refused_displays()
}

#[cfg(all(windows, feature = "gpu-test", not(feature = "headless-sim")))]
pub fn describe_encoders() -> String {
    win::describe_encoders().unwrap_or_else(|e| format!("error: {e}"))
}

#[cfg(all(windows, feature = "gpu-test", not(feature = "headless-sim")))]
pub fn check_encoders() -> String {
    win::check_encoders().unwrap_or_else(|e| format!("error: {e}"))
}

pub fn process_rss_bytes() -> u64 {
    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    {
        super::macos_ffi::process_rss_bytes()
    }
    #[cfg(not(all(target_os = "macos", not(feature = "headless-sim"))))]
    {
        platform::rss_bytes()
    }
}

fn set_thread_priority(performance_mode: bool) {
    platform::boost_thread(performance_mode);
}

// Monitor enumeration

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub primary: bool,
    pub adapter: String,
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    #[cfg(all(windows, not(feature = "headless-sim")))]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Graphics::Dxgi::*;
        use windows::Win32::Graphics::Gdi::{
            EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS,
        };
        let mut out = Vec::new();
        unsafe {
            let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
                return out;
            };
            let mut flat = 0u32;
            let mut ai = 0u32;
            while let Ok(adapter) = factory.EnumAdapters1(ai) {
                let Ok(adesc) = adapter.GetDesc1() else {
                    ai += 1;
                    continue;
                };
                if (adesc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                    ai += 1;
                    continue;
                }
                let adapter_name = String::from_utf16_lossy(
                    &adesc.Description[..adesc
                        .Description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(adesc.Description.len())],
                );
                let mut oi = 0u32;
                while let Ok(output) = adapter.EnumOutputs(oi) {
                    if let Ok(odesc) = output.GetDesc() {
                        let r = odesc.DesktopCoordinates;
                        let mut dm = DEVMODEW {
                            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                            ..Default::default()
                        };
                        let refresh_hz = if EnumDisplaySettingsW(
                            PCWSTR(odesc.DeviceName.as_ptr()),
                            ENUM_CURRENT_SETTINGS,
                            &mut dm,
                        )
                        .as_bool()
                        {
                            dm.dmDisplayFrequency
                        } else {
                            0
                        };
                        out.push(MonitorInfo {
                            index: flat,
                            name: String::from_utf16_lossy(
                                &odesc.DeviceName[..odesc
                                    .DeviceName
                                    .iter()
                                    .position(|&c| c == 0)
                                    .unwrap_or(odesc.DeviceName.len())],
                            ),
                            width: (r.right - r.left) as u32,
                            height: (r.bottom - r.top) as u32,
                            refresh_hz,
                            primary: r.left == 0 && r.top == 0,
                            adapter: adapter_name.clone(),
                        });
                    }
                    flat += 1;
                    oi += 1;
                }
                ai += 1;
            }
        }
        out
    }

    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    {
        super::macos_ffi::enumerate_monitors()
    }

    #[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
    {
        vec![MonitorInfo {
            index: 0,
            name: "\\\\.\\DISPLAY1 (virtual)".into(),
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            primary: true,
            adapter: "Virtual Adapter".into(),
        }]
    }
}

#[cfg(test)]
mod integrated_gpu_tests {
    use super::is_integrated_gpu;

    #[test]
    fn intel_iris_xe_is_integrated() {
        assert!(is_integrated_gpu("Intel(R) Iris(R) Xe Graphics", 128));
    }

    #[test]
    fn amd_igpu_low_vram_is_integrated() {
        assert!(is_integrated_gpu("AMD Radeon(TM) Graphics", 512));
    }

    #[test]
    fn nvidia_discrete_is_not_integrated() {
        assert!(!is_integrated_gpu("NVIDIA GeForce RTX 4070", 12288));
    }

    #[test]
    fn intel_arc_discrete_is_not_integrated() {
        assert!(!is_integrated_gpu("Intel(R) Arc(TM) A770 Graphics", 8192));
    }

    #[test]
    fn amd_discrete_is_not_integrated() {
        assert!(!is_integrated_gpu("AMD Radeon RX 6800 XT", 16384));
    }
}

#[cfg(test)]
mod fs_stall_backoff_tests {
    use super::{
        next_fs_stall_backoff_ms, FS_STALL_BACKOFF_INITIAL_MS, FS_STALL_BACKOFF_MAX_MS,
    };

    #[test]
    fn doubles_from_initial_up_to_cap() {
        let mut backoff = FS_STALL_BACKOFF_INITIAL_MS;
        assert_eq!(backoff, 2_500);
        backoff = next_fs_stall_backoff_ms(backoff);
        assert_eq!(backoff, 5_000);
        backoff = next_fs_stall_backoff_ms(backoff);
        assert_eq!(backoff, 10_000);
        backoff = next_fs_stall_backoff_ms(backoff);
        assert_eq!(backoff, 20_000);
        backoff = next_fs_stall_backoff_ms(backoff);
        assert_eq!(backoff, FS_STALL_BACKOFF_MAX_MS);
        backoff = next_fs_stall_backoff_ms(backoff);
        assert_eq!(backoff, FS_STALL_BACKOFF_MAX_MS);
    }

    #[test]
    fn clamps_sub_initial_and_overflow_inputs() {
        assert_eq!(next_fs_stall_backoff_ms(0), 5_000);
        assert_eq!(next_fs_stall_backoff_ms(1_000), 5_000);
        assert_eq!(
            next_fs_stall_backoff_ms(FS_STALL_BACKOFF_MAX_MS),
            FS_STALL_BACKOFF_MAX_MS
        );
        assert_eq!(next_fs_stall_backoff_ms(u64::MAX), FS_STALL_BACKOFF_MAX_MS);
    }
}

#[cfg(test)]
mod ring_buffer_tests {
    use super::*;

    fn pkt(pts_hns: i64, bytes: usize, keyframe: bool) -> EncodedPacket {
        EncodedPacket {
            track: TrackKind::Video,
            data: Arc::from(vec![0u8; bytes].into_boxed_slice()),
            pts_hns,
            duration_hns: HNS_PER_SECOND / 60,
            keyframe,
            generation: 1,
        }
    }

    fn audio_pkt(pts_hns: i64, bytes: usize) -> EncodedPacket {
        EncodedPacket {
            track: TrackKind::Audio,
            data: Arc::from(vec![0u8; bytes].into_boxed_slice()),
            pts_hns,
            duration_hns: 1024 * HNS_PER_SECOND / 48_000,
            keyframe: true,
            generation: 1,
        }
    }

    fn feed_video(ring: &mut RollingRingBuffer, seconds: u32, gop: u32, frame_bytes: usize) {
        let frames = seconds * 60;
        for i in 0..frames {
            let pts = i as i64 * HNS_PER_SECOND / 60;
            ring.push(pkt(pts, frame_bytes, i % gop == 0));
        }
    }

    #[test]
    fn set_window_updates_the_byte_cap_with_the_window() {
        let mut ring = RollingRingBuffer::new(60, ring_cap_mb(60, 12_000));
        let cap_60 = ring.hard_byte_cap();
        ring.set_window(300, 12_000);
        let cap_300 = ring.hard_byte_cap();
        assert_eq!(cap_300, ring_cap_mb(300, 12_000) * 1024 * 1024);
        assert!(cap_300 > cap_60);
    }

    #[test]
    fn set_window_shrinks_the_cap_when_the_window_shrinks() {
        let mut ring = RollingRingBuffer::new(300, ring_cap_mb(300, 12_000));
        let cap_300 = ring.hard_byte_cap();
        ring.set_window(30, 12_000);
        assert_eq!(ring.hard_byte_cap(), ring_cap_mb(30, 12_000) * 1024 * 1024);
        assert!(ring.hard_byte_cap() < cap_300);
    }

    #[test]
    fn a_300s_window_actually_holds_300s_of_packets() {
        let mut ring = RollingRingBuffer::new(60, ring_cap_mb(60, 12_000));
        ring.set_window(300, 12_000);
        feed_video(&mut ring, 300, 60, 25_000);
        assert!(ring.span_seconds() > 290.0);
    }

    #[test]
    fn cap_never_exceeds_the_hard_ceiling() {
        assert!(ring_cap_mb(600, 150_000) <= 1536);
        assert!(ring_cap_mb(5, 1_000) >= 24);
    }

    #[test]
    fn eviction_never_leaves_a_delta_frame_at_the_front() {
        let mut ring = RollingRingBuffer::new(2, ring_cap_mb(2, 12_000));
        feed_video(&mut ring, 6, 30, 2_000);
        let (video, _) = ring.snapshot(None);
        assert!(!video.is_empty());
        assert!(video[0].keyframe);
    }

    #[test]
    fn multi_track_audio_mic_snapshots_and_evicts_cleanly() {
        let mut ring = RollingRingBuffer::new(5, ring_cap_mb(5, 12_000));
        for i in 0..300 {
            let pts = i as i64 * HNS_PER_SECOND / 60;
            ring.push(pkt(pts, 1024, i % 30 == 0));
            if i % 2 == 0 {
                ring.push(audio_pkt(pts, 256));
                ring.push(EncodedPacket {
                    track: TrackKind::AudioMic,
                    data: Arc::from(vec![1u8; 256].into_boxed_slice()),
                    pts_hns: pts,
                    duration_hns: 1024 * HNS_PER_SECOND / 48_000,
                    keyframe: true,
                    generation: 1,
                });
            }
        }
        let (v, a, m) = ring.snapshot_tracks(Some(2.0));
        assert!(!v.is_empty());
        assert!(!a.is_empty());
        assert_eq!(a.len(), m.len());
        assert!(m.iter().all(|p| p.track == TrackKind::AudioMic));
    }

    #[test]
    fn eviction_keeps_the_buffer_within_its_window() {
        let mut ring = RollingRingBuffer::new(2, ring_cap_mb(2, 12_000));
        feed_video(&mut ring, 10, 30, 1_000);
        assert!(ring.span_seconds() <= 3.5);
    }

    #[test]
    fn clear_and_shrink_empties_everything_and_zeroes_bytes() {
        let mut ring = RollingRingBuffer::new(5, 24);
        feed_video(&mut ring, 2, 30, 1_000);
        ring.push(audio_pkt(0, 512));
        assert!(ring.bytes() > 0);
        ring.clear_and_shrink();
        assert_eq!(ring.bytes(), 0);
        assert_eq!(ring.video_frames(), 0);
        assert_eq!(ring.span_seconds(), 0.0);
        let (v, a) = ring.snapshot(None);
        assert!(v.is_empty() && a.is_empty());
    }

    #[test]
    fn snapshot_without_a_limit_returns_the_whole_buffer() {
        let mut ring = RollingRingBuffer::new(10, ring_cap_mb(10, 12_000));
        feed_video(&mut ring, 5, 60, 1_000);
        let (video, _) = ring.snapshot(None);
        assert_eq!(video.len(), 300);
    }

    #[test]
    fn snapshot_with_a_limit_returns_roughly_that_many_seconds() {
        let mut ring = RollingRingBuffer::new(60, ring_cap_mb(60, 12_000));
        feed_video(&mut ring, 60, 60, 1_000);
        let (video, _) = ring.snapshot(Some(10.0));
        let span =
            (video.last().unwrap().pts_hns - video[0].pts_hns) as f32 / HNS_PER_SECOND as f32;
        assert!((9.0..=12.5).contains(&span));
        assert!(video[0].keyframe);
    }

    #[test]
    fn snapshot_limit_larger_than_the_buffer_returns_everything() {
        let mut ring = RollingRingBuffer::new(10, ring_cap_mb(10, 12_000));
        feed_video(&mut ring, 4, 60, 1_000);
        let (video, _) = ring.snapshot(Some(999.0));
        assert_eq!(video.len(), 240);
    }

    #[test]
    fn snapshot_never_mixes_generations() {
        let mut ring = RollingRingBuffer::new(10, ring_cap_mb(10, 12_000));
        for i in 0..60 {
            ring.push(EncodedPacket {
                track: TrackKind::Video,
                data: Arc::from(vec![0u8; 100].into_boxed_slice()),
                pts_hns: i as i64 * HNS_PER_SECOND / 60,
                duration_hns: HNS_PER_SECOND / 60,
                keyframe: i % 30 == 0,
                generation: 1,
            });
        }
        for i in 60..120 {
            ring.push(EncodedPacket {
                track: TrackKind::Video,
                data: Arc::from(vec![0u8; 100].into_boxed_slice()),
                pts_hns: i as i64 * HNS_PER_SECOND / 60,
                duration_hns: HNS_PER_SECOND / 60,
                keyframe: i % 30 == 0,
                generation: 2,
            });
        }
        let (video, _) = ring.snapshot(None);
        assert!(!video.is_empty());
        assert!(video.iter().all(|p| p.generation == 2));
        assert!(video[0].keyframe);
    }

    #[test]
    fn snapshot_on_an_empty_ring_is_empty_not_a_panic() {
        let ring = RollingRingBuffer::new(5, 24);
        let (v, a) = ring.snapshot(None);
        assert!(v.is_empty() && a.is_empty());
    }

    #[test]
    fn audio_is_trimmed_alongside_video() {
        let mut ring = RollingRingBuffer::new(2, ring_cap_mb(2, 12_000));
        for i in 0..240 {
            let pts = i as i64 * HNS_PER_SECOND / 60;
            ring.push(pkt(pts, 500, i % 30 == 0));
            if i % 3 == 0 {
                ring.push(audio_pkt(pts, 200));
            }
        }
        let (_, audio) = ring.snapshot(None);
        assert!(audio.len() < 120);
    }

    #[test]
    fn audio_does_not_accumulate_when_the_video_track_is_empty() {
        let mut ring = RollingRingBuffer::new(30, 24);
        for i in 0..(60 * 300) {
            ring.push(audio_pkt(i as i64 * HNS_PER_SECOND / 60, 128));
        }
        assert!(ring.audio_packets() <= 1_900);
        assert!(ring.bytes() <= 24 * 1024 * 1024);
    }

    #[test]
    fn byte_counter_matches_the_packets_that_remain() {
        let mut ring = RollingRingBuffer::new(2, ring_cap_mb(2, 12_000));
        feed_video(&mut ring, 8, 30, 2_000);
        for i in 0..100 {
            ring.push(audio_pkt(i as i64 * HNS_PER_SECOND / 60, 300));
        }
        let (video, audio) = ring.snapshot(None);
        let expected: usize = video
            .iter()
            .chain(audio.iter())
            .map(|p| p.heap_size())
            .sum();
        assert!(ring.bytes() > 0);
        assert!(ring.bytes() >= expected / 2);
    }

    #[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
    #[test]
    fn direct_recording_from_idle_writes_mp4_with_zero_ring_and_returns_to_idle() {
        let dir = std::env::temp_dir().join(format!("kage-rec-idle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let engine = CaptureEngine::new();
        let cfg = RecorderConfig {
            output_dir: dir.clone(),
            target_fps: 60,
            ..Default::default()
        };

        let out_path = engine.start_recording(cfg, None).unwrap();
        assert!(engine.is_recording());
        assert!(!engine.is_ring_enabled());
        assert_eq!(engine.stats().ring_bytes, 0);

        std::thread::sleep(Duration::from_millis(250));
        let (res, _) = engine.stop_recording().unwrap();
        assert!(!engine.is_recording());
        assert!(!engine.is_running());
        assert_eq!(res.path, out_path);
        assert!(res.size_bytes > 0);
        assert!(Path::new(&res.path).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
    #[test]
    fn direct_recording_while_armed_keeps_replay_buffer_running() {
        let dir = std::env::temp_dir().join(format!("kage-rec-armed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let engine = CaptureEngine::new();
        let cfg = RecorderConfig {
            output_dir: dir.clone(),
            target_fps: 60,
            ..Default::default()
        };

        engine.start(cfg.clone()).unwrap();
        assert!(engine.is_running() && engine.is_ring_enabled());

        let _ = engine.start_recording(cfg, None).unwrap();
        assert!(engine.is_recording());
        std::thread::sleep(Duration::from_millis(200));
        let (res, _) = engine.stop_recording().unwrap();

        assert!(!engine.is_recording());
        assert!(engine.is_running() && engine.is_ring_enabled());
        assert!(res.size_bytes > 0);

        engine.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod aspect_ratio_tests {
    use super::{compute_aspect_fit_rect, compute_canvas_dimensions};

    fn assert_fit_invariants(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> (i32, i32, i32, i32) {
        let (l, t, r, b) = compute_aspect_fit_rect(src_w, src_h, dst_w, dst_h);
        assert!(l >= 0 && t >= 0 && r <= dst_w as i32 && b <= dst_h as i32);
        assert_eq!(l % 2, 0, "left {l} must be even");
        assert_eq!(t % 2, 0, "top {t} must be even");
        assert_eq!(r % 2, 0, "right {r} must be even");
        assert_eq!(b % 2, 0, "bottom {b} must be even");
        let fit_w = (r - l) as f64;
        let fit_h = (b - t) as f64;
        assert!(fit_w >= 2.0 && fit_h >= 2.0);
        let src_ar = src_w as f64 / src_h as f64;
        let fit_ar = fit_w / fit_h;
        let rel_err = (src_ar - fit_ar).abs() / src_ar;
        assert!(
            rel_err < 0.005,
            "aspect ratio mismatch for {src_w}x{src_h} -> {dst_w}x{dst_h}: src_ar={src_ar:.4}, fit_ar={fit_ar:.4}, rect=({l},{t},{r},{b})"
        );
        (l, t, r, b)
    }

    #[test]
    fn same_aspect_ratio_fills_canvas() {
        for (sw, sh, dw, dh) in [
            (1600, 900, 1920, 1080),
            (1920, 1080, 1600, 900),
            (1280, 720, 1920, 1080),
            (2560, 1440, 1920, 1080),
            (1920, 1080, 1920, 1080),
        ] {
            assert_eq!(
                assert_fit_invariants(sw, sh, dw, dh),
                (0, 0, dw as i32, dh as i32)
            );
        }
    }

    #[test]
    fn narrower_aspect_ratios_pillarbox_cleanly() {
        assert_eq!(assert_fit_invariants(1280, 960, 1920, 1080), (240, 0, 1680, 1080));
        assert_eq!(assert_fit_invariants(1440, 1080, 1920, 1080), (240, 0, 1680, 1080));
        assert_eq!(assert_fit_invariants(1680, 1050, 1920, 1080), (96, 0, 1824, 1080));
        let (l54, _, r54, _) = assert_fit_invariants(1280, 1024, 1920, 1080);
        assert!(l54 > 0 && r54 < 1920);
        let (lp, tp, rp, bp) = assert_fit_invariants(1080, 1920, 1920, 1080);
        assert!(lp > 0 && tp == 0 && rp < 1920 && bp == 1080);
        let (ls, _, rs, _) = assert_fit_invariants(1000, 1000, 1920, 1080);
        assert!(ls > 0 && rs < 1920);
    }

    #[test]
    fn wider_and_odd_aspect_ratios_letterbox_cleanly() {
        for (sw, sh, dw, dh) in [
            (2560, 1080, 1920, 1080),
            (3440, 1440, 1920, 1080),
            (3840, 1080, 1920, 1080),
            (1920, 1080, 1280, 960),
            (1920, 1080, 1920, 1200),
            (1366, 768, 1920, 1080),
            (1366, 768, 1600, 900),
            (1152, 864, 1920, 1080),
        ] {
            assert_fit_invariants(sw, sh, dw, dh);
        }
    }

    #[test]
    fn canvas_dimensions_preserve_aspect_with_max_height_and_even_bounds() {
        assert_eq!(compute_canvas_dimensions(1920, 1080, 0, 0, 0), (1920, 1080));
        assert_eq!(compute_canvas_dimensions(2560, 1440, 0, 0, 1080), (1920, 1080));
        assert_eq!(compute_canvas_dimensions(3440, 1440, 0, 0, 1080), (2580, 1080));
        assert_eq!(compute_canvas_dimensions(2560, 1600, 0, 0, 1080), (1728, 1080));
        assert_eq!(compute_canvas_dimensions(1600, 1200, 0, 0, 1080), (1440, 1080));
        assert_eq!(compute_canvas_dimensions(1080, 1920, 0, 0, 1080), (608, 1080));
        assert_eq!(compute_canvas_dimensions(1366, 768, 0, 0, 0), (1366, 768));
        assert_eq!(compute_canvas_dimensions(1367, 769, 0, 0, 0), (1366, 768));
        assert_eq!(compute_canvas_dimensions(0, 0, 0, 0, 0), (1920, 1080));
        assert_eq!(compute_canvas_dimensions(1600, 900, 1280, 720, 480), (1280, 720));
    }
}

#[cfg(test)]
mod macos_foundation_tests {
    use super::*;

    #[test]
    fn apple_videotoolbox_vendor_serializes() {
        let json = serde_json::to_string(&EncoderVendor::AppleVideoToolbox).unwrap();
        assert_eq!(json, "\"apple-videotoolbox\"");
        let parsed: EncoderVendor = serde_json::from_str("\"apple-videotoolbox\"").unwrap();
        assert_eq!(parsed, EncoderVendor::AppleVideoToolbox);
        assert_eq!(EncoderVendor::AppleVideoToolbox.label(), "Apple VideoToolbox");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_default_output_dir_uses_movies() {
        let home = std::env::var("HOME").expect("HOME set on macOS");
        let expected = PathBuf::from(home).join("Movies").join("KAGE");
        assert_eq!(default_output_dir(), expected);
    }

    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    #[test]
    fn macos_host_metrics_and_qpc_clock_use_swift_bridge() {
        let monitors = enumerate_monitors();
        let ffi_monitors = crate::media::macos_ffi::enumerate_monitors();
        assert!(!monitors.is_empty());
        assert_eq!(monitors.len(), ffi_monitors.len());
        assert_eq!(monitors[0].width, ffi_monitors[0].width);
        assert_eq!(monitors[0].height, ffi_monitors[0].height);
        assert_eq!(monitors[0].adapter, ffi_monitors[0].adapter);
        assert!(!monitors[0].name.contains("(virtual)"));

        let nested = std::env::temp_dir()
            .join("kage-nonexistent-disk-probe")
            .join("nested");
        let rec_free = free_disk_bytes(&nested).expect("free disk bytes should resolve");
        let ffi_free =
            crate::media::macos_ffi::free_disk_bytes(&nested).expect("ffi free disk bytes");
        assert!(rec_free > 0);
        assert!(
            rec_free.abs_diff(ffi_free) < 64 * 1024 * 1024,
            "recorder free_disk_bytes ({rec_free}) should match macos_ffi ({ffi_free})"
        );

        let rec_rss = process_rss_bytes();
        let ffi_rss = crate::media::macos_ffi::process_rss_bytes();
        assert!(rec_rss > 0);
        assert!(
            rec_rss.abs_diff(ffi_rss) < 8 * 1024 * 1024,
            "recorder process_rss_bytes ({rec_rss}) should match macos_ffi ({ffi_rss})"
        );

        let clock = QpcClock::new();
        let t0 = clock.now_hns();
        std::thread::sleep(Duration::from_millis(20));
        let t1 = clock.now_hns();
        assert!(t1 > t0, "QpcClock should advance monotonically");
        assert!(
            t1 - t0 >= 100_000,
            "20ms sleep should advance at least 10ms in HNS, got {}",
            t1 - t0
        );
        let raw_uptime = crate::media::macos_ffi::uptime_hns();
        let mapped = clock.to_hns(raw_uptime);
        assert!(
            mapped >= t1 && mapped - t1 < 5 * HNS_PER_SECOND,
            "QpcClock::to_hns must anchor raw uptime to clock origin (mapped={mapped}, t1={t1})"
        );
    }
}

#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]
mod macos_video_tests {
    use super::*;

    fn split_annex_b_nalus(bytes: &[u8]) -> Vec<&[u8]> {
        let mut nalus = Vec::new();
        let mut i = 0usize;
        let mut start: Option<usize> = None;
        while i + 4 <= bytes.len() {
            if bytes[i..i + 4] == [0x00, 0x00, 0x00, 0x01] {
                if let Some(s) = start {
                    nalus.push(&bytes[s..i]);
                }
                i += 4;
                start = Some(i);
            } else {
                i += 1;
            }
        }
        if let Some(s) = start {
            if s < bytes.len() {
                nalus.push(&bytes[s..]);
            }
        }
        nalus
    }

    fn verify_avcc_length_prefixed_packet(pkt: &[u8]) -> usize {
        let mut offset = 0usize;
        let mut nalu_count = 0usize;
        while offset < pkt.len() {
            assert!(
                offset + 4 <= pkt.len(),
                "truncated 4-byte NALU length header at offset {offset} of {}",
                pkt.len()
            );
            let nalu_len =
                u32::from_be_bytes([pkt[offset], pkt[offset + 1], pkt[offset + 2], pkt[offset + 3]])
                    as usize;
            offset += 4;
            assert!(nalu_len > 0, "AVCC/HVCC NALU length must be non-zero");
            assert!(
                offset + nalu_len <= pkt.len(),
                "NALU length {nalu_len} overruns packet len {}",
                pkt.len()
            );
            offset += nalu_len;
            nalu_count += 1;
        }
        assert_eq!(offset, pkt.len());
        nalu_count
    }

    #[test]
    fn videotoolbox_encodes_synthetic_nv12_and_emits_sequence_header() {
        for codec in [Codec::H264, Codec::Hevc] {
            let (header, pkt, is_key) =
                super::mac::test_encode_synthetic_nv12(codec, 640, 360, 4_000, 60, true)
                    .expect("VideoToolbox encode should succeed");
            assert!(!header.is_empty(), "SPS/PPS/VPS header must be populated");
            assert!(!pkt.is_empty());
            assert!(is_key, "force_keyframe must yield an IDR packet");

            assert!(
                header.starts_with(&[0x00, 0x00, 0x00, 0x01]),
                "sequence_header must use Annex-B 4-byte start codes"
            );
            let param_sets = split_annex_b_nalus(&header);
            match codec {
                Codec::H264 => {
                    assert_eq!(param_sets.len(), 2, "H.264 expects SPS + PPS");
                    assert_eq!(param_sets[0][0] & 0x1F, 7, "first H.264 param set must be SPS");
                    assert_eq!(param_sets[1][0] & 0x1F, 8, "second H.264 param set must be PPS");
                }
                Codec::Hevc => {
                    assert_eq!(param_sets.len(), 3, "HEVC expects VPS + SPS + PPS");
                    assert_eq!((param_sets[0][0] >> 1) & 0x3F, 32, "first HEVC param set must be VPS");
                    assert_eq!((param_sets[1][0] >> 1) & 0x3F, 33, "second HEVC param set must be SPS");
                    assert_eq!((param_sets[2][0] >> 1) & 0x3F, 34, "third HEVC param set must be PPS");
                }
            }

            let nalu_count = verify_avcc_length_prefixed_packet(&pkt);
            assert!(nalu_count >= 1, "encoded packet must contain at least one length-prefixed NALU");
        }
    }

    #[test]
    fn macos_invalid_codec_and_missing_monitor_fail_cleanly() {
        let err = crate::media::macos_ffi::vt_test_encode_nv12(99, 640, 360, 4_000, 60, true)
            .expect_err("unsupported codec must fail");
        assert!(err.contains("unsupported codec"), "unexpected error: {err}");

        let dir = std::env::temp_dir().join(format!("kage-mac-bad-mon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let engine = CaptureEngine::new();
        let cfg = RecorderConfig {
            output_dir: dir.clone(),
            monitor_index: 9_999,
            capture_system_audio: false,
            capture_microphone: false,
            ..Default::default()
        };
        let err = engine
            .start(cfg)
            .expect_err("nonexistent monitor index must return error");
        assert!(
            err.to_string().contains("9999"),
            "expected missing monitor error, got: {err}"
        );
        assert!(!engine.is_running());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn macos_recovery_exhausts_when_subsequent_sessions_never_emit_header() {
        use crate::media::macos_ffi::MacVideoCallbacks;

        let cfg = RecorderConfig::default();
        let shared = Arc::new(SharedState::new(&cfg));
        let fmt = Arc::new(Mutex::new(None));
        let clock = Arc::new(QpcClock::new());
        let fps_frames = Arc::new(AtomicU32::new(0));

        let make_sink = || super::mac::MacVideoSink {
            shared: Arc::clone(&shared),
            fmt: Arc::clone(&fmt),
            clock: Arc::clone(&clock),
            adapter_name: "Apple GPU".into(),
            codec_name: "H.264".into(),
            generation: 1,
            fps_frames: Arc::clone(&fps_frames),
            last_pts_hns: Mutex::new(-1),
            got_header: AtomicBool::new(false),
            runtime_error: Mutex::new(None),
        };

        let mut recovery = super::mac::RecoveryState::new();
        let sink1 = make_sink();
        assert_eq!(recovery.record_failure("transient glitch"), Some(40));
        assert_eq!(recovery.startup_failures, 1);

        // Session 1 emits a header -> sets shared `fmt` AND per-session `got_header`.
        sink1.on_header(
            VideoFormatHeader {
                width: 640,
                height: 360,
                fps_num: 60,
                fps_den: 1,
                bitrate: 4_000_000,
                profile: 100,
                codec: 0,
                sequence_header: vec![0, 0, 0, 1, 0x67],
            },
            true,
        );
        assert!(fmt.lock().is_some());
        recovery.reset_if_header_received(&sink1.got_header);
        assert_eq!(recovery.startup_failures, 0);
        assert_eq!(recovery.backoff_ms, 40);

        // Subsequent sessions fail before emitting a header even though `fmt` remains populated.
        let sink2 = make_sink();
        for expected_delay in [40, 80, 160, 320] {
            recovery.reset_if_header_received(&sink2.got_header);
            assert_eq!(
                recovery.record_failure("ScreenCaptureKit stream stopped: display sleep"),
                Some(expected_delay)
            );
        }
        recovery.reset_if_header_received(&sink2.got_header);
        assert_eq!(
            recovery.record_failure("ScreenCaptureKit stream stopped: display sleep"),
            None
        );
        assert_eq!(recovery.startup_failures, 5);
    }

    #[test]
    fn macos_direct_writer_waits_for_keyframe_and_clears_guard_on_early_stop() {
        let dir = std::env::temp_dir().join(format!("kage-mac-dw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let (seq_hdr, key_nal, is_key) =
            super::mac::test_encode_synthetic_nv12(Codec::H264, 640, 360, 2_000, 30, true)
                .expect("synthetic H.264 encode");
        assert!(is_key);

        let header = VideoFormatHeader {
            width: 640,
            height: 360,
            fps_num: 30,
            fps_den: 1,
            bitrate: 2_000_000,
            profile: 100,
            codec: 0,
            sequence_header: seq_hdr,
        };

        // 1. Stopping before a keyframe returns Err and clears all SharedState recording fields.
        let cfg = RecorderConfig::default();
        let shared = Arc::new(SharedState::new(&cfg));
        let (tx, rx) = mpsc::sync_channel::<EncodedPacket>(16);
        let no_key_path = dir.join("no_key.mp4");
        *shared.direct_tx.lock() = Some(tx.clone());
        shared.recording_active.store(true, Ordering::Release);
        *shared.recording_started_at.lock() = Some(Instant::now());
        *shared.recording_path.write() = Some(no_key_path.to_string_lossy().to_string());

        tx.send(EncodedPacket {
            track: TrackKind::Video,
            data: Arc::from(key_nal.as_slice()),
            pts_hns: 0,
            duration_hns: HNS_PER_SECOND / 30,
            keyframe: false,
            generation: 1,
        })
        .unwrap();
        drop(tx);
        *shared.direct_tx.lock() = None;

        let err = super::mac::run_direct_writer(
            &no_key_path,
            &header,
            rx,
            Arc::clone(&shared.recording_bytes),
            false,
            false,
            Arc::clone(&shared),
        )
        .expect_err("stopping without a keyframe must return error");
        assert!(err.to_string().contains("keyframe"));
        assert!(shared.direct_tx.lock().is_none());
        assert!(!shared.recording_active.load(Ordering::Acquire));
        assert!(shared.recording_started_at.lock().is_none());
        assert!(shared.recording_path.read().is_none());

        // 2. Leading non-keyframe is ignored until keyframe arrives, then writer succeeds.
        let valid_path = dir.join("after_key.mp4");
        let frame_hns = HNS_PER_SECOND / 30;
        let pkts = vec![
            EncodedPacket {
                track: TrackKind::Video,
                data: Arc::from(key_nal.as_slice()),
                pts_hns: 0,
                duration_hns: frame_hns,
                keyframe: false,
                generation: 1,
            },
            EncodedPacket {
                track: TrackKind::Video,
                data: Arc::from(key_nal.as_slice()),
                pts_hns: frame_hns,
                duration_hns: frame_hns,
                keyframe: true,
                generation: 1,
            },
            EncodedPacket {
                track: TrackKind::Video,
                data: Arc::from(key_nal.as_slice()),
                pts_hns: frame_hns * 2,
                duration_hns: frame_hns,
                keyframe: true,
                generation: 1,
            },
        ];
        let (dur, size, has_audio) =
            super::mac::test_run_direct_writer(&valid_path, &header, pkts, false, false)
                .expect("direct writer should succeed after keyframe");
        assert!(size > 0);
        assert!(!has_audio);
        assert!(dur > 0.03);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One keyframe per `video_s` entry and unbroken audio over `audio_s` seconds.
    fn clip_packets(
        video_s: &[f64],
        audio_s: std::ops::Range<f64>,
    ) -> (VideoFormatHeader, Vec<EncodedPacket>, Vec<EncodedPacket>) {
        let (sequence_header, key_nal, _) =
            super::mac::test_encode_synthetic_nv12(Codec::H264, 640, 360, 2_000, 30, true)
                .expect("synthetic H.264 encode");
        let header = VideoFormatHeader {
            width: 640,
            height: 360,
            fps_num: 30,
            fps_den: 1,
            bitrate: 2_000_000,
            profile: 100,
            codec: 0,
            sequence_header,
        };
        let (_pcm, aac) =
            crate::media::audio::macos_test_resample_mix_aac_frames(48_000, 2, 0.4, 0.0, 24)
                .expect("synthetic AAC encode");
        let hns = |s: f64| (s * HNS_PER_SECOND as f64) as i64;
        let packet = |track, data: &[u8], pts_hns, duration_hns| EncodedPacket {
            track,
            data: Arc::from(data),
            pts_hns,
            duration_hns,
            keyframe: true,
            generation: 1,
        };
        let video = video_s
            .iter()
            .map(|&t| packet(TrackKind::Video, &key_nal, hns(t), HNS_PER_SECOND / 30))
            .collect();
        let aac_hns = (1024 * HNS_PER_SECOND) / 48_000;
        let audio = (hns(audio_s.start) / aac_hns..hns(audio_s.end) / aac_hns)
            .map(|i| {
                let data = &aac[i as usize % aac.len()];
                packet(TrackKind::Audio, data, i * aac_hns, aac_hns)
            })
            .collect();
        (header, video, audio)
    }

    fn frames(range: std::ops::Range<f64>) -> Vec<f64> {
        let n = ((range.end - range.start) * 30.0) as usize;
        (0..n).map(|i| range.start + i as f64 / 30.0).collect()
    }

    fn assert_mux_is_quick(name: &str, video_s: &[f64], audio_s: std::ops::Range<f64>) {
        let (header, video, audio) = clip_packets(video_s, audio_s.clone());
        let mic: Vec<_> = audio
            .iter()
            .map(|p| EncodedPacket { track: TrackKind::AudioMic, ..p.clone() })
            .collect();
        let out = std::env::temp_dir().join(format!("kage-{name}-{}.mp4", std::process::id()));
        let start = Instant::now();
        let res = super::mac::mux(&out, &header, &video, &audio, &mic);
        let took = start.elapsed();
        println!("{name}: {res:?} after {took:?}");
        res.expect("the clip must be saved");
        assert!(took < Duration::from_secs(5), "saving took {took:?}");
        let probed = crate::media::library::probe(&out).expect("probe");
        assert!(probed.has_audio);
        let want = video_s.last().unwrap().max(audio_s.end) as f32;
        assert!((probed.duration_seconds - want).abs() < 0.3, "{} s, want {want} s", probed.duration_seconds);
        let _ = std::fs::remove_file(&out);
    }

    /// A still screen sends no frames, so the last frame can be much older than the last sound.
    #[test]
    fn macos_mux_saves_a_clip_whose_video_ends_before_the_audio() {
        assert_mux_is_quick("video-ends-first", &frames(0.0..2.0), 0.0..20.0);
    }

    #[test]
    fn macos_mux_saves_a_clip_whose_audio_ends_before_the_video() {
        assert_mux_is_quick("audio-ends-first", &frames(0.0..20.0), 0.0..2.0);
    }

    #[test]
    fn macos_mux_saves_a_clip_with_a_still_screen_in_the_middle() {
        let mut video = frames(0.0..2.0);
        video.extend(frames(18.0..20.0));
        assert_mux_is_quick("still-middle", &video, 0.0..20.0);
    }

    #[test]
    fn macos_recording_survives_a_still_screen() {
        let mut times = frames(0.0..2.0);
        times.extend(frames(25.0..26.0));
        let (header, video, audio) = clip_packets(&times, 0.0..26.0);
        let mut packets = [video, audio].concat();
        packets.sort_by_key(|p| p.pts_hns);
        let out = std::env::temp_dir().join(format!("kage-still-rec-{}.mp4", std::process::id()));
        let start = Instant::now();
        let res = super::mac::test_run_direct_writer(&out, &header, packets, true, false);
        let took = start.elapsed();
        println!("still-recording: {res:?} after {took:?}");
        res.expect("the recording must be saved");
        assert!(took < Duration::from_secs(5), "writing took {took:?}");
        let probed = crate::media::library::probe(&out).expect("probe");
        assert!((probed.duration_seconds - 26.0).abs() < 0.3, "{} s", probed.duration_seconds);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn macos_mux_skips_early_audio_packets_without_clamping() {
        use crate::media::audio::macos_test_resample_mix_aac_frames;
        use crate::media::library::probe;

        let dir = std::env::temp_dir().join(format!("kage-mac-early-audio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let (seq_hdr, key_nal, _) =
            super::mac::test_encode_synthetic_nv12(Codec::H264, 640, 360, 2_000, 30, true)
                .expect("synthetic H.264 encode");
        let header = VideoFormatHeader {
            width: 640,
            height: 360,
            fps_num: 30,
            fps_den: 1,
            bitrate: 2_000_000,
            profile: 100,
            codec: 0,
            sequence_header: seq_hdr,
        };

        let frame_hns = HNS_PER_SECOND / 30;
        let base_pts = 1_000_000i64; // 100ms offset
        let video_pkts: Vec<EncodedPacket> = (0..15i64)
            .map(|i| EncodedPacket {
                track: TrackKind::Video,
                data: Arc::from(key_nal.as_slice()),
                pts_hns: base_pts + i * frame_hns,
                duration_hns: frame_hns,
                keyframe: true,
                generation: 1,
            })
            .collect();

        let (_pcm, aac_frames) = macos_test_resample_mix_aac_frames(48_000, 2, 0.4, 0.0, 24)
            .expect("synthetic AAC encode");
        let aac_dur_hns = (1024 * HNS_PER_SECOND) / 48_000;
        let audio_pkts: Vec<EncodedPacket> = aac_frames
            .iter()
            .enumerate()
            .map(|(i, data)| EncodedPacket {
                track: TrackKind::Audio,
                data: Arc::from(data.as_slice()),
                pts_hns: i as i64 * aac_dur_hns,
                duration_hns: aac_dur_hns,
                keyframe: true,
                generation: 1,
            })
            .collect();
        let mic_pkts: Vec<EncodedPacket> = audio_pkts
            .iter()
            .map(|p| EncodedPacket {
                track: TrackKind::AudioMic,
                ..p.clone()
            })
            .collect();

        let out = dir.join("early_audio.mp4");
        super::mac::mux(&out, &header, &video_pkts, &audio_pkts, &mic_pkts)
            .expect("mux with leading early audio packets should succeed");
        let probed = probe(&out).expect("probe early_audio.mp4");
        assert!(probed.has_audio);
        assert!(
            probed.duration_seconds <= 0.65,
            "duration should match ~0.5s video without clamped audio drift, got {}",
            probed.duration_seconds
        );

        let all_early_audio = vec![audio_pkts[0].clone()];
        let out_no_post_audio = dir.join("all_early_audio.mp4");
        super::mac::mux(&out_no_post_audio, &header, &video_pkts, &all_early_audio, &[])
            .expect("mux where all audio packets precede base_pts should succeed");
        let probed2 = probe(&out_no_post_audio).expect("probe all_early_audio.mp4");
        assert!(!probed2.has_audio);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod encoder_route_tests {
    use super::*;
    use EncoderRoute::{Display, Other};

    #[test]
    fn a_laptop_with_two_gpus_encodes_on_the_discrete_one() {
        assert_eq!(encoder_routes(EncoderGpu::Auto, true, &[false], false), [Other(0), Display]);
    }

    #[test]
    fn on_battery_auto_leaves_the_discrete_gpu_asleep() {
        assert_eq!(encoder_routes(EncoderGpu::Auto, true, &[false], true), [Display, Other(0)]);
        assert_eq!(encoder_routes(EncoderGpu::Discrete, true, &[false], true), [Other(0), Display]);
    }

    #[test]
    fn a_discrete_gpu_that_drives_the_display_keeps_the_encoder() {
        assert_eq!(encoder_routes(EncoderGpu::Auto, false, &[true], false), [Display, Other(0)]);
        assert_eq!(encoder_routes(EncoderGpu::Auto, false, &[false], false), [Display, Other(0)]);
    }

    #[test]
    fn one_gpu_or_the_display_setting_stays_on_the_display_gpu() {
        assert_eq!(encoder_routes(EncoderGpu::Auto, true, &[], false), [Display]);
        assert_eq!(encoder_routes(EncoderGpu::Discrete, true, &[true], false), [Display, Other(0)]);
        assert_eq!(encoder_routes(EncoderGpu::Display, true, &[false], false), [Display, Other(0)]);
    }

    #[test]
    fn three_gpus_are_all_tried_before_the_cpu() {
        assert_eq!(
            encoder_routes(EncoderGpu::Auto, true, &[false, true], false),
            [Other(0), Display, Other(1)]
        );
    }

    #[test]
    fn only_steady_frame_loss_moves_encoding_back() {
        let run = |windows: &[(u64, u32)]| {
            windows.iter().fold(0, |bad, &(lost, encoded)| next_bad_windows(bad, lost, encoded))
        };
        assert_eq!(run(&[(10, 20); 6]), OTHER_GPU_BAD_WINDOWS);
        assert_eq!(run(&[(10, 20), (10, 20), (0, 30)]), 0, "one good window starts over");
        assert_eq!(run(&[(3, 27); 6]), 0, "a tenth is tolerated");
        assert_eq!(run(&[(0, 0); 6]), 0, "nothing captured is not a loss");
    }
}

#[cfg(all(test, windows, not(feature = "headless-sim")))]
mod win_gpu_tests {
    use super::win::{
        open_gpu_encoder, other_gpus, ColorConverter, EncoderDevice, EncoderRequest, FrameBridge,
        HardwareEncoder, EncoderInput, MfSession, ALL_INPUTS,
    };
    use super::*;
    use windows::core::Interface;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{
        D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    };
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::Media::MediaFoundation::IMFDXGIBuffer;

    fn create_test_d3d11() -> Option<(ID3D11Device, ID3D11DeviceContext, String, u64)> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let mut idx = 0u32;
            while let Ok(adapter) = factory.EnumAdapters1(idx) {
                let Ok(desc) = adapter.GetDesc1() else {
                    idx += 1;
                    continue;
                };
                if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                    idx += 1;
                    continue;
                }
                let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
                let mut device = None;
                let mut context = None;
                let mut level = D3D_FEATURE_LEVEL::default();
                if D3D11CreateDevice(
                    &adapter,
                    windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    Some(&mut level),
                    Some(&mut context),
                )
                .is_ok()
                {
                    if let (Some(dev), Some(ctx)) = (device, context) {
                        if dev.cast::<ID3D11VideoDevice>().is_ok() {
                            let name = String::from_utf16_lossy(
                                &desc.Description[..desc
                                    .Description
                                    .iter()
                                    .position(|&c| c == 0)
                                    .unwrap_or(desc.Description.len())],
                            );
                            let vram_mb = (desc.DedicatedVideoMemory / (1024 * 1024)) as u64;
                            return Some((dev, ctx, name, vram_mb));
                        }
                    }
                }
                idx += 1;
            }
            None
        }
    }

    /// Windows' software GPU: a real second adapter on any machine.
    fn warp_device() -> (ID3D11Device, ID3D11DeviceContext) {
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                None,
                windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .expect("WARP device");
        }
        (device.unwrap(), context.unwrap())
    }

    fn nv12_texture(device: &ID3D11Device, w: u32, h: u32, usage: D3D11_USAGE, cpu: u32) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: if usage == D3D11_USAGE_STAGING { 0 } else { D3D11_BIND_SHADER_RESOURCE.0 as u32 },
            CPUAccessFlags: cpu,
            MiscFlags: 0,
        };
        let mut tex = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.expect("nv12 texture");
        tex.unwrap()
    }

    /// A display GPU without an encoder.
    fn warp_display() -> EncoderDevice {
        let (device, context) = warp_device();
        EncoderDevice {
            device,
            context,
            luid: Default::default(),
            name: "Microsoft Basic Render Driver".into(),
            vram_mb: 0,
        }
    }

    fn request(display: &EncoderDevice, codec: Codec) -> EncoderRequest<'_> {
        EncoderRequest {
            display,
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 12_000,
            codec,
            performance_mode: false,
        }
    }

    /// Gets 60 frames from the display GPU accepted and returns (packets, keyframes).
    /// A busy encoder may refuse a frame, so a refused one is offered again.
    fn encode_frames(encoder: &mut HardwareEncoder, display: &EncoderDevice) -> (u32, u32) {
        let src = nv12_texture(&display.device, 1920, 1080, D3D11_USAGE_DEFAULT, 0);
        let (mut packets, mut keys) = (0, 0);
        let mut accepted = 0i64;
        let started = Instant::now();
        let mut ticks_after_last = 0;
        while ticks_after_last < 30 && started.elapsed() < Duration::from_secs(5) {
            let mut count = |_: &[u8], _: i64, _: i64, key: bool| {
                packets += 1;
                keys += u32::from(key);
            };
            encoder.drain(&mut count).expect("drain");
            if accepted == 60 {
                ticks_after_last += 1;
            } else if encoder
                .submit(&src, accepted * 166_667, 166_667, accepted == 0)
                .expect("submit")
            {
                accepted += 1;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        assert_eq!(accepted, 60, "the encoder stopped taking frames");
        (packets, keys)
    }

    #[test]
    fn encoding_moves_to_another_gpu_when_the_display_gpu_cannot_encode() {
        if create_test_d3d11().is_none() {
            return;
        }
        let _mf = MfSession::new().expect("media foundation");
        let display = warp_display();
        let others = other_gpus(display.luid);
        let integrated: Vec<bool> = others.iter().map(|g| g.integrated).collect();
        let routes = encoder_routes(EncoderGpu::Display, true, &integrated, false);
        assert_eq!(routes[0], EncoderRoute::Display);

        let cases = [Codec::H264, Codec::Hevc].into_iter().flat_map(|c| ALL_INPUTS.iter().map(move |&i| (c, i)));
        for (codec, input) in cases {
            let (mut encoder, route) =
                match open_gpu_encoder(&request(&display, codec), &others, &routes, &[input]) {
                    Ok(o) => o,
                    // This PC has no GPU encoder at all.
                    Err(RecorderError::NoEncoder) => return,
                    Err(e) => panic!("{codec:?}: {e}"),
                };
            assert!(matches!(route, EncoderRoute::Other(_)), "{route:?}");
            assert!(encoder.info.hardware);
            assert_eq!(encoder.input, Some(input));
            assert_ne!(encoder.info.adapter_name, display.name);
            let (packets, keys) = encode_frames(&mut encoder, &display);
            assert!(packets >= 50 && keys >= 1, "{codec:?} {input:?}: {packets} packets, {keys} keyframes");
        }
    }

    #[test]
    fn the_cpu_encodes_only_when_no_gpu_is_left() {
        let _mf = MfSession::new().expect("media foundation");
        let display = warp_display();
        let opened = open_gpu_encoder(&request(&display, Codec::Hevc), &[], &[], ALL_INPUTS);
        assert!(matches!(opened, Err(RecorderError::NoEncoder)));

        let mut encoder =
            HardwareEncoder::create_software(&request(&display, Codec::Hevc)).expect("CPU encoder");
        assert!(!encoder.info.hardware);
        assert_eq!(encoder.info.codec, "H.264", "Windows has no HEVC encoder on the CPU");
        let (packets, keys) = encode_frames(&mut encoder, &display);
        assert!(packets >= 50 && keys >= 1, "{packets} packets, {keys} keyframes");
    }

    #[test]
    fn bridge_carries_every_frame_intact_between_two_gpus() {
        let Some((device, context, name, vram_mb)) = create_test_d3d11() else {
            return;
        };
        let (warp, warp_ctx) = warp_device();
        let target = EncoderDevice { device, context, luid: Default::default(), name, vram_mb };

        let sizes = [(1920u32, 1080u32), (1366, 768), (1280, 962)];
        for (input, (w, h)) in ALL_INPUTS.iter().flat_map(|&i| sizes.map(|s| (i, s))) {
            // Luma and chroma differ per frame, row and column, so a shifted plane cannot pass.
            let pixels = |frame: u32| -> Vec<u8> {
                (0..w * h * 3 / 2)
                    .map(|i| ((i % w) * 3 + (i / w) * 7 + frame * 31 + u32::from(i >= w * h) * 101) as u8)
                    .collect()
            };
            let mut bridge = FrameBridge::new(&warp, &warp_ctx, &target, input, w, h).expect("bridge");
            let src = nv12_texture(&warp, w, h, D3D11_USAGE_DEFAULT, 0);
            let read = nv12_texture(&target.device, w, h, D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.0 as u32);

            for frame in 0..6u32 {
                let data = pixels(frame);
                let got = unsafe {
                    warp_ctx.UpdateSubresource(&src, 0, None, data.as_ptr().cast(), w, 0);
                    bridge.exchange(&src, i64::from(frame) * 100).expect("exchange")
                };
                let Some((buffer, pts)) = got else {
                    assert_eq!(frame, 0, "only the first frame has nothing before it");
                    continue;
                };
                assert_eq!(pts, i64::from(frame - 1) * 100, "a frame keeps its own timestamp");
                let expected = pixels(frame - 1);
                if input == EncoderInput::Memory {
                    let mut ptr: *mut u8 = std::ptr::null_mut();
                    let mut len = 0u32;
                    unsafe {
                        buffer.Lock(&mut ptr, None, Some(&mut len)).unwrap();
                        let got = std::slice::from_raw_parts(ptr, len as usize);
                        assert!(got == expected, "{w}x{h} frame {frame} in memory");
                        buffer.Unlock().unwrap();
                    }
                    continue;
                }
                unsafe {
                    let mut raw = std::ptr::null_mut();
                    buffer
                        .cast::<IMFDXGIBuffer>()
                        .unwrap()
                        .GetResource(&ID3D11Texture2D::IID, &mut raw)
                        .unwrap();
                    let tex = ID3D11Texture2D::from_raw(raw);
                    target.context.CopyResource(&read, &tex);
                    let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                    target.context.Map(&read, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
                    for row in 0..(h * 3 / 2) as usize {
                        let line = std::slice::from_raw_parts(
                            (map.pData as *const u8).add(row * map.RowPitch as usize),
                            w as usize,
                        );
                        let at = row * w as usize;
                        assert!(line == &expected[at..at + w as usize], "{w}x{h} frame {frame} row {row}");
                    }
                    target.context.Unmap(&read, 0);
                }
            }
        }
    }

    fn make_bgra_texture(device: &ID3D11Device, w: u32, h: u32) -> ID3D11Texture2D {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .expect("CreateTexture2D");
            tex.unwrap()
        }
    }

    #[test]
    fn color_converter_handles_all_aspect_ratios_and_rapid_resolution_switches() {
        let Some((device, context, adapter_name, vram_mb)) = create_test_d3d11() else {
            return;
        };
        let _mf = MfSession::new().expect("MF startup");

        let mut converter = ColorConverter::new(
            &device,
            &context,
            1920,
            1080,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_MODE_ROTATION_IDENTITY,
            1920,
            1080,
            60,
            false,
        )
        .expect("ColorConverter 1920x1080");

        let mut encoder = HardwareEncoder::create(
            &device,
            1920,
            1080,
            60,
            12_000,
            Codec::H264,
            false,
            &adapter_name,
            vram_mb,
        )
        .expect("HardwareEncoder 1920x1080");

        let sequence = [
            (1920, 1080),
            (1600, 900),
            (1920, 1080),
            (1600, 900),
            (1280, 960),
            (1440, 1080),
            (1280, 1024),
            (1680, 1050),
            (1366, 768),
            (2560, 1080),
            (1080, 1920),
            (1920, 1080),
        ];

        let mut encoded_packets = 0usize;
        let frame_hns = HNS_PER_SECOND / 60;
        let mut pts = 0i64;

        for (idx, &(w, h)) in sequence.iter().enumerate() {
            let src = make_bgra_texture(&device, w, h);
            let nv12 = converter
                .convert(&src, DXGI_MODE_ROTATION_IDENTITY)
                .unwrap_or_else(|e| panic!("convert failed at {w}x{h}: {e}"));
            let _ = encoder.drain(|_, _, _, _| {
                encoded_packets += 1;
            });
            let accepted = encoder
                .submit(nv12, pts, frame_hns, idx == 0)
                .expect("encoder submit");
            if !accepted {
                std::thread::sleep(Duration::from_millis(8));
                let _ = encoder.drain(|_, _, _, _| {
                    encoded_packets += 1;
                });
                let _ = encoder.submit(nv12, pts, frame_hns, idx == 0);
            }
            let _ = encoder.drain(|_, _, _, _| {
                encoded_packets += 1;
            });
            pts += frame_hns;
        }

        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(10));
            let _ = encoder.drain(|_, _, _, _| {
                encoded_packets += 1;
            });
            if encoded_packets > 0 {
                break;
            }
        }
        assert!(encoded_packets > 0, "expected encoded H.264 packets across mode switches");

        // Also verify a 4:3 encoder canvas cleanly handles 16:9 and 21:9 sources.
        let mut conv_43 = ColorConverter::new(
            &device,
            &context,
            1280,
            960,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_MODE_ROTATION_IDENTITY,
            1280,
            960,
            60,
            false,
        )
        .expect("ColorConverter 4:3");
        for (w, h) in [(1920, 1080), (2560, 1080), (1600, 900)] {
            let src = make_bgra_texture(&device, w, h);
            conv_43
                .convert(&src, DXGI_MODE_ROTATION_IDENTITY)
                .unwrap_or_else(|e| panic!("4:3 canvas convert failed for {w}x{h}: {e}"));
        }
    }
}
