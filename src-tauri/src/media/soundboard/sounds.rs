//! Soundboard file import, audio decoding (48 kHz stereo f32), and bounded LRU cache.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::media::audio::SAMPLE_RATE;
use crate::settings::Settings;

pub const MAX_SOUND_SECS: f32 = 15.0;
pub const CACHE_CAP_BYTES: usize = 64 * 1024 * 1024;
pub const TOO_LONG_ERROR: &str =
    "This sound is longer than 15 seconds. Trim it first, then add it again.";
pub const MISSING_ERROR: &str = "Sound file is missing. Add it again.";
pub const UNSUPPORTED_EXT_ERROR: &str = "Use a WAV, MP3, OGG or FLAC file.";

/// Decoded 48 kHz interleaved stereo f32 PCM.
pub type Pcm = Arc<[f32]>;

fn supported_extension(path: &Path) -> Result<String, String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "wav" | "mp3" | "ogg" | "flac"))
        .ok_or_else(|| UNSUPPORTED_EXT_ERROR.to_string())
}

pub fn decode_file(path: &Path) -> Result<Pcm, String> {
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

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "Could not find an audio track in this file.".to_string())?;
    let track_id = track.id;
    let codec_params = track.codec_params.clone();

    if let (Some(n_frames), Some(rate)) = (codec_params.n_frames, codec_params.sample_rate) {
        if rate > 0 && (n_frames as f64) > (MAX_SOUND_SECS as f64 * rate as f64) + 1.0 {
            return Err(TOO_LONG_ERROR.to_string());
        }
    }

    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|_| "Could not decode this audio file.".to_string())?;

    let mut stereo_in: Vec<f32> = Vec::new();
    let mut sample_rate: u32 = codec_params.sample_rate.unwrap_or(0);
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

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
        if ch == 0 || spec.rate == 0 {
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

        match ch {
            1 => {
                stereo_in.reserve(samples.len() * 2);
                for &s in samples {
                    let v = if s.is_finite() { s } else { 0.0 };
                    stereo_in.push(v);
                    stereo_in.push(v);
                }
            }
            2 => {
                stereo_in.reserve(samples.len());
                for &s in samples {
                    stereo_in.push(if s.is_finite() { s } else { 0.0 });
                }
            }
            n => {
                let frames = samples.len() / n;
                stereo_in.reserve(frames * 2);
                for frame in samples.chunks_exact(n) {
                    let l = if frame[0].is_finite() { frame[0] } else { 0.0 };
                    let r = if frame[1].is_finite() { frame[1] } else { 0.0 };
                    stereo_in.push(l);
                    stereo_in.push(r);
                }
            }
        }

        let decoded_frames = stereo_in.len() / 2;
        if (decoded_frames as f64) > (MAX_SOUND_SECS as f64 * sample_rate as f64) + 1.0 {
            return Err(TOO_LONG_ERROR.to_string());
        }
    }

    if stereo_in.is_empty() || sample_rate == 0 {
        return Err("Could not read this audio file.".to_string());
    }

    let resampled = resample_stereo_linear(&stereo_in, sample_rate, SAMPLE_RATE);
    if duration_secs(&resampled) > MAX_SOUND_SECS + 1e-4 {
        return Err(TOO_LONG_ERROR.to_string());
    }

    Ok(Arc::from(resampled))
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

/// Validates by decoding, then copies into `soundboard_dir()` as `<id>.<ext>`.
/// Returns `(copied_path, pcm)`.
pub fn import_file(src: &Path, id: &str) -> Result<(PathBuf, Pcm), String> {
    let ext = supported_extension(src)?;
    let pcm = decode_file(src)?;
    let dir = soundboard_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create soundboard folder: {e}"))?;
    let dest = dir.join(format!("{id}.{ext}"));
    std::fs::copy(src, &dest).map_err(|e| format!("Could not copy sound file: {e}"))?;
    Ok((dest, pcm))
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

    fn write_mono_pcm16_wav(path: &Path, sample_rate: u32, frames: usize) {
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
            let s = ((i as f32 * 440.0 * std::f32::consts::TAU / sample_rate as f32).sin()
                * 16000.0) as i16;
            buf.extend_from_slice(&s.to_le_bytes());
        }
        f.write_all(&buf).unwrap();
    }

    fn temp_wav(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("kage-sb-{}-{name}", std::process::id()))
    }

    #[test]
    fn decodes_mono_44k_wav_to_48k_stereo() {
        let path = temp_wav("mono44k.wav");
        write_mono_pcm16_wav(&path, 44_100, 44_100);
        let pcm = decode_file(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(pcm.len() % 2, 0);
        let dur = duration_secs(&pcm);
        assert!((dur - 1.0).abs() < 0.01, "expected ~1.0s, got {dur}");
    }

    #[test]
    fn rejects_longer_than_15s() {
        let path = temp_wav("long16s.wav");
        write_mono_pcm16_wav(&path, 8_000, 8_000 * 16);
        let err = decode_file(&path).unwrap_err();
        let _ = std::fs::remove_file(&path);
        assert_eq!(err, TOO_LONG_ERROR);
    }

    #[test]
    fn rejects_unknown_extension() {
        let path = temp_wav("x.txt");
        let err = decode_file(&path).unwrap_err();
        assert_eq!(err, "Use a WAV, MP3, OGG or FLAC file.");
    }

    #[test]
    fn decode_missing_file_returns_missing_error() {
        let path = temp_wav("does-not-exist-9999.wav");
        let _ = std::fs::remove_file(&path);
        let err = decode_file(&path).unwrap_err();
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
