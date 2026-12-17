//! Soundboard file import, trim-aware audio decoding (48 kHz stereo f32),
//! streaming waveform peak extraction, and bounded LRU cache.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CodecParameters, Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::media::audio::SAMPLE_RATE;
use crate::settings::Settings;

pub const CACHE_CAP_BYTES: usize = 64 * 1024 * 1024;
pub const MIN_TRIM_SPAN_MS: u32 = 50;
pub const EDGE_FADE_MS: usize = 5;
pub const MIN_WAVEFORM_BINS: usize = 100;
pub const MAX_WAVEFORM_BINS: usize = 2000;
pub const MISSING_ERROR: &str = "Sound file is missing. Add it again.";
pub const UNSUPPORTED_EXT_ERROR: &str = "Use a WAV, MP3, OGG or FLAC file.";

/// Decoded 48 kHz interleaved stereo f32 PCM.
pub type Pcm = Arc<[f32]>;

/// Result of importing a sound file into the app soundboard directory.
#[derive(Debug, Clone)]
pub struct ImportedSound {
    pub path: PathBuf,
    pub duration_ms: Option<u32>,
}

/// Downsampled waveform peak envelope for the in-app trim UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformData {
    pub duration_ms: u32,
    pub peaks: Vec<f32>,
}

fn supported_extension(path: &Path) -> Result<String, String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "wav" | "mp3" | "ogg" | "flac"))
        .ok_or_else(|| UNSUPPORTED_EXT_ERROR.to_string())
}

struct OpenedAudio {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    codec_params: CodecParameters,
}

fn open_audio(path: &Path) -> Result<OpenedAudio, String> {
    let ext = supported_extension(path)?;
    let file = std::fs::File::open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            MISSING_ERROR.to_string()
        } else {
            format!("Could not open sound file: {e}")
        }
    })?;

    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(&ext);

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| "Could not read this audio file.".to_string())?;

    let format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "Could not find an audio track in this file.".to_string())?;
    let track_id = track.id;
    let codec_params = track.codec_params.clone();

    let decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|_| "Could not decode this audio file.".to_string())?;

    Ok(OpenedAudio {
        format,
        decoder,
        track_id,
        codec_params,
    })
}

fn ms_to_frames(ms: u32, sample_rate: u32) -> u64 {
    ((ms as f64) * (sample_rate as f64) / 1000.0).round() as u64
}

fn frames_to_ms(frames: u64, sample_rate: u32) -> u32 {
    if sample_rate == 0 {
        return 0;
    }
    ((frames as f64) * 1000.0 / (sample_rate as f64))
        .round()
        .clamp(1.0, u32::MAX as f64) as u32
}

/// Applies a short linear fade-in / fade-out (5 ms at 48 kHz) at trimmed cut edges
/// so cuts off zero crossings do not click.
fn apply_edge_fades(pcm: &mut [f32], fade_in: bool, fade_out: bool) {
    let total_frames = pcm.len() / 2;
    if total_frames == 0 || (!fade_in && !fade_out) {
        return;
    }
    let fade_frames = ((SAMPLE_RATE as usize) * EDGE_FADE_MS / 1000).min(total_frames / 2);
    if fade_frames == 0 {
        return;
    }
    if fade_in {
        for i in 0..fade_frames {
            let g = i as f32 / fade_frames as f32;
            pcm[i * 2] *= g;
            pcm[i * 2 + 1] *= g;
        }
    }
    if fade_out {
        for i in 0..fade_frames {
            let g = i as f32 / fade_frames as f32;
            let frame = total_frames - 1 - i;
            pcm[frame * 2] *= g;
            pcm[frame * 2 + 1] *= g;
        }
    }
}

/// Decodes `[start_ms, end_ms)` of `path` to 48 kHz interleaved stereo f32 PCM.
/// Seeks before `start_ms` when supported, discards frames before `start_ms`,
/// stops decoding immediately once past `end_ms`, and applies 5 ms edge fades at cut edges.
pub fn decode_file(path: &Path, start_ms: u32, end_ms: Option<u32>) -> Result<Pcm, String> {
    if let Some(end) = end_ms {
        if end <= start_ms {
            return Err("Trim end must be after trim start.".to_string());
        }
    }

    let mut opened = open_audio(path)?;
    let mut cursor_frame: u64 = 0;

    if start_ms > 0 {
        if let (Some(tb), Some(rate)) = (
            opened.codec_params.time_base,
            opened.codec_params.sample_rate,
        ) {
            if rate > 0 {
                let target_time = Time::new(
                    (start_ms / 1000) as u64,
                    f64::from(start_ms % 1000) / 1000.0,
                );
                match opened.format.seek(
                    SeekMode::Coarse,
                    SeekTo::Time {
                        time: target_time,
                        track_id: Some(opened.track_id),
                    },
                ) {
                    Ok(seeked) if seeked.actual_ts <= seeked.required_ts => {
                        let actual_t = tb.calc_time(seeked.actual_ts);
                        let secs = actual_t.seconds as f64 + actual_t.frac;
                        cursor_frame = (secs * rate as f64).round().max(0.0) as u64;
                        opened.decoder.reset();
                    }
                    _ => {
                        // Fall back cleanly to decoding from frame 0 and discarding frames before start.
                        opened = open_audio(path)?;
                        cursor_frame = 0;
                    }
                }
            }
        }
    }

    let OpenedAudio {
        mut format,
        mut decoder,
        track_id,
        codec_params,
    } = opened;

    let mut stereo_in: Vec<f32> = Vec::new();
    let mut sample_rate: u32 = codec_params.sample_rate.unwrap_or(0);
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut hit_end = false;

    loop {
        if sample_rate > 0 {
            if let Some(end) = end_ms {
                if cursor_frame >= ms_to_frames(end, sample_rate) {
                    hit_end = true;
                    break;
                }
            }
        }

        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => {
                if stereo_in.is_empty() {
                    return Err("Could not read this audio file.".to_string());
                }
                break;
            }
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(_) => {
                if stereo_in.is_empty() {
                    return Err("Could not decode this audio file.".to_string());
                }
                break;
            }
        };

        let spec = *decoded.spec();
        let ch = spec.channels.count();
        let pkt_frames = decoded.frames() as u64;
        if ch == 0 || spec.rate == 0 || pkt_frames == 0 {
            continue;
        }
        sample_rate = spec.rate;

        let start_frame = ms_to_frames(start_ms, sample_rate);
        let end_frame = end_ms.map(|e| ms_to_frames(e, sample_rate));

        let pkt_end = cursor_frame.saturating_add(pkt_frames);
        if pkt_end <= start_frame {
            cursor_frame = pkt_end;
            continue;
        }
        if let Some(ef) = end_frame {
            if cursor_frame >= ef {
                hit_end = true;
                break;
            }
        }

        let take_from = start_frame.saturating_sub(cursor_frame) as usize;
        let take_to = match end_frame {
            Some(ef) => (ef.saturating_sub(cursor_frame) as usize).min(pkt_frames as usize),
            None => pkt_frames as usize,
        };
        cursor_frame = pkt_end;

        if take_to <= take_from {
            if let Some(ef) = end_frame {
                if cursor_frame >= ef {
                    hit_end = true;
                    break;
                }
            }
            continue;
        }

        let cap = decoded.capacity() as u64;
        let need_new = match sample_buf.as_ref() {
            Some(buf) => buf.capacity() < decoded.capacity() * ch,
            None => true,
        };
        if need_new {
            sample_buf = Some(SampleBuffer::<f32>::new(cap, spec));
        }

        let buf = sample_buf.as_mut().unwrap();
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();
        let slice_start = take_from * ch;
        let slice_end = (take_to * ch).min(samples.len());
        let slice = &samples[slice_start..slice_end];

        match ch {
            1 => {
                stereo_in.reserve(slice.len() * 2);
                for &s in slice {
                    let v = if s.is_finite() { s } else { 0.0 };
                    stereo_in.push(v);
                    stereo_in.push(v);
                }
            }
            2 => {
                stereo_in.reserve(slice.len());
                for &s in slice {
                    stereo_in.push(if s.is_finite() { s } else { 0.0 });
                }
            }
            n => {
                let frames = slice.len() / n;
                stereo_in.reserve(frames * 2);
                for frame in slice.chunks_exact(n) {
                    let l = if frame[0].is_finite() { frame[0] } else { 0.0 };
                    let r = if frame[1].is_finite() { frame[1] } else { 0.0 };
                    stereo_in.push(l);
                    stereo_in.push(r);
                }
            }
        }

        if let Some(ef) = end_frame {
            if cursor_frame >= ef {
                hit_end = true;
                break;
            }
        }
    }

    if stereo_in.is_empty() || sample_rate == 0 {
        if start_ms > 0 {
            return Err("Trim range is outside the audio file.".to_string());
        }
        return Err("Could not read this audio file.".to_string());
    }

    let mut resampled = resample_stereo_linear(&stereo_in, sample_rate, SAMPLE_RATE);
    apply_edge_fades(&mut resampled, start_ms > 0, end_ms.is_some() || hit_end);

    Ok(Arc::from(resampled))
}

/// Validates an audio file by probing and decoding a single valid audio packet
/// (without decoding the entire file into RAM), and returns its estimated duration in ms.
pub fn probe_and_validate(path: &Path) -> Result<Option<u32>, String> {
    let OpenedAudio {
        mut format,
        mut decoder,
        track_id,
        codec_params,
    } = open_audio(path)?;

    let mut sample_rate: u32 = codec_params.sample_rate.unwrap_or(0);
    let mut got_audio = false;
    let mut first_end_ts: u64 = 0;
    let mut total_dur: u64 = 0;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => {
                return Err("Could not read this audio file.".to_string());
            }
        };

        if packet.track_id() != track_id {
            continue;
        }

        let pkt_ts = packet.ts();
        let pkt_dur = packet.dur();

        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                if spec.channels.count() > 0 && spec.rate > 0 && decoded.frames() > 0 {
                    sample_rate = spec.rate;
                    got_audio = true;
                    first_end_ts = pkt_ts.saturating_add(pkt_dur);
                    total_dur = pkt_dur;
                    break;
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(_) => {
                return Err("Could not decode this audio file.".to_string());
            }
        }
    }

    if !got_audio || sample_rate == 0 {
        return Err("Could not read this audio file.".to_string());
    }

    if let Some(n_frames) = codec_params.n_frames {
        if n_frames > 0 {
            return Ok(Some(frames_to_ms(n_frames, sample_rate)));
        }
    }

    // Header lacked n_frames (e.g. VBR MP3 without Xing header): scan packet headers
    // only (O(1) memory, no PCM decode) to compute total duration.
    if let Some(tb) = codec_params.time_base {
        let mut max_end_ts = first_end_ts;
        loop {
            match format.next_packet() {
                Ok(p) => {
                    if p.track_id() == track_id {
                        total_dur = total_dur.saturating_add(p.dur());
                        max_end_ts = max_end_ts.max(p.ts().saturating_add(p.dur()));
                    }
                }
                Err(SymphoniaError::ResetRequired) => continue,
                Err(_) => break,
            }
        }
        let dur_ts = max_end_ts.max(total_dur);
        if dur_ts > 0 {
            let t = tb.calc_time(dur_ts);
            let ms = ((t.seconds as f64 + t.frac) * 1000.0)
                .round()
                .clamp(1.0, u32::MAX as f64) as u32;
            return Ok(Some(ms));
        }
    }

    Ok(None)
}

/// Decodes the full file while streaming peaks into O(bins) memory (never keeps full PCM).
pub fn extract_waveform(path: &Path, bins: usize) -> Result<WaveformData, String> {
    let bins = bins.clamp(MIN_WAVEFORM_BINS, MAX_WAVEFORM_BINS);
    let OpenedAudio {
        mut format,
        mut decoder,
        track_id,
        codec_params,
    } = open_audio(path)?;

    let mut sample_rate: u32 = codec_params.sample_rate.unwrap_or(0);
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    // Adaptive doubling peak buffer: holds at most `2 * bins` f32 values at any time.
    let mut buckets: Vec<f32> = Vec::with_capacity(bins * 2);
    let mut stride: u64 = 1;
    let mut cur_peak: f32 = 0.0;
    let mut cur_count: u64 = 0;
    let mut total_frames: u64 = 0;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => {
                if total_frames == 0 {
                    return Err("Could not read this audio file.".to_string());
                }
                break;
            }
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(_) => {
                if total_frames == 0 {
                    return Err("Could not decode this audio file.".to_string());
                }
                break;
            }
        };

        let spec = *decoded.spec();
        let ch = spec.channels.count();
        let pkt_frames = decoded.frames();
        if ch == 0 || spec.rate == 0 || pkt_frames == 0 {
            continue;
        }
        sample_rate = spec.rate;

        let cap = decoded.capacity() as u64;
        let need_new = match sample_buf.as_ref() {
            Some(buf) => buf.capacity() < decoded.capacity() * ch,
            None => true,
        };
        if need_new {
            sample_buf = Some(SampleBuffer::<f32>::new(cap, spec));
        }

        let buf = sample_buf.as_mut().unwrap();
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();

        for frame in samples.chunks_exact(ch) {
            let mut amp = 0.0_f32;
            for &s in frame {
                if s.is_finite() {
                    amp = amp.max(s.abs());
                }
            }
            cur_peak = cur_peak.max(amp.min(1.0));
            cur_count += 1;
            if cur_count == stride {
                buckets.push(cur_peak);
                cur_peak = 0.0;
                cur_count = 0;
                if buckets.len() == bins * 2 {
                    for i in 0..bins {
                        buckets[i] = buckets[i * 2].max(buckets[i * 2 + 1]);
                    }
                    buckets.truncate(bins);
                    stride = stride.saturating_mul(2);
                }
            }
        }
        total_frames = total_frames.saturating_add((samples.len() / ch) as u64);
    }

    if total_frames == 0 || sample_rate == 0 {
        return Err("Could not read this audio file.".to_string());
    }
    if cur_count > 0 {
        buckets.push(cur_peak);
    }

    let duration_ms = frames_to_ms(total_frames, sample_rate);
    let max_bucket = buckets.len().saturating_sub(1);
    let mut peaks = Vec::with_capacity(bins);

    for b in 0..bins {
        let f0 = ((b as u128) * (total_frames as u128) / (bins as u128)) as u64;
        let f1 = (((b + 1) as u128) * (total_frames as u128) / (bins as u128)) as u64;
        let f_end = f1.max(f0 + 1).min(total_frames) - 1;
        let i0 = ((f0 / stride) as usize).min(max_bucket);
        let i1 = ((f_end / stride) as usize).min(max_bucket);
        let mut p = 0.0_f32;
        for &v in &buckets[i0..=i1] {
            if v > p {
                p = v;
            }
        }
        peaks.push(p);
    }

    Ok(WaveformData { duration_ms, peaks })
}

fn resample_stereo_linear(src: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    if in_rate == out_rate || src.len() < 2 {
        return src.to_vec();
    }
    let in_frames = src.len() / 2;
    let out_frames = ((in_frames as f64) * (out_rate as f64) / (in_rate as f64))
        .round()
        .max(1.0) as usize;
    let mut out = Vec::with_capacity(out_frames * 2);
    let ratio = in_rate as f64 / out_rate as f64;
    let last_frame = in_frames - 1;

    for i in 0..out_frames {
        let pos = i as f64 * ratio;
        let idx = (pos.floor() as usize).min(last_frame);
        let next = (idx + 1).min(last_frame);
        let frac = (pos - idx as f64) as f32;

        let l0 = src[idx * 2];
        let r0 = src[idx * 2 + 1];
        let l1 = src[next * 2];
        let r1 = src[next * 2 + 1];
        out.push(l0 + (l1 - l0) * frac);
        out.push(r0 + (r1 - r0) * frac);
    }

    out
}

pub fn duration_secs(pcm: &[f32]) -> f32 {
    (pcm.len() / 2) as f32 / SAMPLE_RATE as f32
}

pub fn soundboard_dir() -> PathBuf {
    Settings::config_path()
        .parent()
        .map(|p| p.join("soundboard"))
        .unwrap_or_else(|| PathBuf::from("soundboard"))
}

/// Validates by probing and decoding a first packet (never loads the entire file into RAM),
/// then copies into `soundboard_dir()` as `<id>.<ext>`.
pub fn import_file(src: &Path, id: &str) -> Result<ImportedSound, String> {
    let ext = supported_extension(src)?;
    let duration_ms = probe_and_validate(src)?;
    let dir = soundboard_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create soundboard folder: {e}"))?;
    let dest = dir.join(format!("{id}.{ext}"));
    std::fs::copy(src, &dest).map_err(|e| format!("Could not copy sound file: {e}"))?;
    Ok(ImportedSound {
        path: dest,
        duration_ms,
    })
}

pub struct SoundCache {
    entries: HashMap<String, Pcm>,
    order: VecDeque<String>,
    bytes: usize,
    cap_bytes: usize,
}

impl SoundCache {
    pub fn new(cap_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            cap_bytes,
        }
    }

    #[inline]
    fn pcm_bytes(pcm: &Pcm) -> usize {
        pcm.len() * std::mem::size_of::<f32>()
    }

    fn touch(&mut self, slot_id: &str) {
        if let Some(pos) = self.order.iter().position(|id| id == slot_id) {
            self.order.remove(pos);
        }
        self.order.push_back(slot_id.to_string());
    }

    pub fn get(&mut self, slot_id: &str) -> Option<Pcm> {
        let pcm = self.entries.get(slot_id).cloned()?;
        self.touch(slot_id);
        Some(pcm)
    }

    pub fn insert(&mut self, slot_id: &str, pcm: Pcm) {
        self.remove(slot_id);
        let entry_bytes = Self::pcm_bytes(&pcm);
        if entry_bytes > self.cap_bytes {
            return;
        }
        while self.bytes + entry_bytes > self.cap_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(Self::pcm_bytes(&evicted));
            }
        }
        self.entries.insert(slot_id.to_string(), pcm);
        self.order.push_back(slot_id.to_string());
        self.bytes += entry_bytes;
    }

    pub fn remove(&mut self, slot_id: &str) {
        if let Some(evicted) = self.entries.remove(slot_id) {
            self.bytes = self.bytes.saturating_sub(Self::pcm_bytes(&evicted));
            if let Some(pos) = self.order.iter().position(|id| id == slot_id) {
                self.order.remove(pos);
            }
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_mono_pcm16_wav_with<F: Fn(usize) -> i16>(
        path: &Path,
        sample_rate: u32,
        frames: usize,
        sample_fn: F,
    ) {
        let data_bytes = (frames * 2) as u32;
        let riff_size = 36 + data_bytes;
        let byte_rate = sample_rate * 2;
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&riff_size.to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        f.write_all(&1u16.to_le_bytes()).unwrap(); // mono
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&byte_rate.to_le_bytes()).unwrap();
        f.write_all(&2u16.to_le_bytes()).unwrap(); // block align
        f.write_all(&16u16.to_le_bytes()).unwrap(); // bits per sample
        f.write_all(b"data").unwrap();
        f.write_all(&data_bytes.to_le_bytes()).unwrap();
        let mut buf = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            buf.extend_from_slice(&sample_fn(i).to_le_bytes());
        }
        f.write_all(&buf).unwrap();
    }

    fn write_mono_pcm16_wav(path: &Path, sample_rate: u32, frames: usize) {
        write_mono_pcm16_wav_with(path, sample_rate, frames, |i| {
            ((i as f32 * 440.0 * std::f32::consts::TAU / sample_rate as f32).sin() * 16000.0) as i16
        });
    }

    fn temp_wav(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("kage-sb-{}-{name}", std::process::id()))
    }

    #[test]
    fn decodes_mono_44k_wav_to_48k_stereo() {
        let path = temp_wav("mono44k.wav");
        write_mono_pcm16_wav(&path, 44_100, 44_100);
        let pcm = decode_file(&path, 0, None).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(pcm.len() % 2, 0);
        let dur = duration_secs(&pcm);
        assert!((dur - 1.0).abs() < 0.01, "expected ~1.0s, got {dur}");
    }

    #[test]
    fn accepts_longer_than_15s() {
        let path = temp_wav("long20s.wav");
        write_mono_pcm16_wav(&path, 8_000, 8_000 * 20);
        let dur_ms = probe_and_validate(&path).unwrap();
        assert_eq!(dur_ms, Some(20_000));
        let pcm = decode_file(&path, 0, None).unwrap();
        let _ = std::fs::remove_file(&path);
        let dur = duration_secs(&pcm);
        assert!((dur - 20.0).abs() < 0.05, "expected ~20.0s, got {dur}");
    }

    #[test]
    fn decode_trimmed_range_returns_only_range_with_edge_fades() {
        let path = temp_wav("trim18s.wav");
        // Constant non-zero DC signal so edge fades are unmistakably testable.
        write_mono_pcm16_wav_with(&path, 8_000, 8_000 * 18, |_| 16_000);
        let pcm = decode_file(&path, 12_000, Some(14_500)).unwrap();
        let _ = std::fs::remove_file(&path);

        let dur = duration_secs(&pcm);
        assert!((dur - 2.5).abs() < 0.02, "expected ~2.5s, got {dur}");
        // Cut edges faded to ~0 to avoid clicks.
        assert!(pcm[0].abs() < 1e-4, "expected fade-in at frame 0, got {}", pcm[0]);
        assert!(
            pcm[pcm.len() - 1].abs() < 1e-4,
            "expected fade-out at last frame, got {}",
            pcm[pcm.len() - 1]
        );
        // Middle of selection retains full amplitude (~16000 / 32768 ≈ 0.488).
        let mid = (pcm.len() / 2) & !1;
        assert!(
            (pcm[mid] - (16_000.0 / 32_768.0)).abs() < 0.02,
            "expected steady amplitude in middle, got {}",
            pcm[mid]
        );
    }

    #[test]
    fn extract_waveform_streams_clamped_bins_and_exact_peaks() {
        let path = temp_wav("waveform4s.wav");
        // First 2s silent, second 2s loud (~0.5).
        write_mono_pcm16_wav_with(&path, 8_000, 8_000 * 4, |i| {
            if i < 8_000 * 2 {
                0
            } else {
                16_384
            }
        });
        // Bins below minimum clamp to 100.
        let wf = extract_waveform(&path, 20).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(wf.peaks.len(), MIN_WAVEFORM_BINS);
        assert_eq!(wf.duration_ms, 4_000);
        assert!(wf.peaks[10] < 0.01, "first half should be quiet: {}", wf.peaks[10]);
        assert!(
            (wf.peaks[80] - 0.5).abs() < 0.02,
            "second half should be ~0.5: {}",
            wf.peaks[80]
        );
        assert!(wf.peaks.iter().all(|&p| (0.0..=1.0).contains(&p)));
    }

    #[test]
    fn rejects_unknown_extension() {
        let path = temp_wav("x.txt");
        let err = decode_file(&path, 0, None).unwrap_err();
        assert_eq!(err, "Use a WAV, MP3, OGG or FLAC file.");
    }

    #[test]
    fn decode_missing_file_returns_missing_error() {
        let path = temp_wav("does-not-exist-9999.wav");
        let _ = std::fs::remove_file(&path);
        let err = decode_file(&path, 0, None).unwrap_err();
        assert_eq!(err, MISSING_ERROR);
    }

    #[test]
    fn cache_evicts_least_recent_over_cap() {
        let mut cache = SoundCache::new(1000);
        let a: Pcm = vec![0.1_f32; 100].into(); // 400 bytes
        let b: Pcm = vec![0.2_f32; 100].into(); // 400 bytes
        let c: Pcm = vec![0.3_f32; 100].into(); // 400 bytes

        cache.insert("a", a);
        cache.insert("b", b);
        assert!(cache.get("a").is_some()); // a is now most recent, b is LRU
        cache.insert("c", c);

        assert!(cache.get("b").is_none());
        assert!(cache.get("a").is_some());
        assert!(cache.get("c").is_some());
        assert!(cache.bytes() <= 1000);
    }

    #[test]
    fn evicted_entry_survives_in_live_arc() {
        let mut cache = SoundCache::new(1000);
        let a: Pcm = vec![0.42_f32; 150].into(); // 600 bytes
        let b: Pcm = vec![0.77_f32; 150].into(); // 600 bytes
        cache.insert("a", a);
        let live = cache.get("a").unwrap();
        cache.insert("b", b); // forces eviction of "a"
        assert!(cache.get("a").is_none());
        assert_eq!(live.len(), 150);
        assert!((live[0] - 0.42).abs() < 1e-6);
    }
}
