//! Safe Rust FFI wrappers around KAGE's macOS Swift static library (`KageMacOS`).

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::audio::{AudioDevice, AudioSessionApp};
use super::library::{FitExportPlan, ProbeResult};
use super::recorder::{MonitorInfo, RResult, RecorderError, VideoFormatHeader};
use crate::foreground::ForegroundGame;
use crate::power::PowerState;

type KageAudioPacketCb = extern "C" fn(
    ctx: *mut c_void,
    track: u8,
    data_ptr: *const u8,
    data_len: usize,
    pts_hns: i64,
    duration_hns: i64,
);

type KageAudioPcmHook = extern "C" fn(
    ctx: *mut c_void,
    source: u8,
    samples: *const f32,
    count: usize,
    out: *mut f32,
    out_capacity: usize,
) -> usize;

type KageAudioErrorCb = extern "C" fn(ctx: *mut c_void, msg_utf8: *const c_char);

type KageAudioDriftCb = extern "C" fn(ctx: *mut c_void, drift_tenths_ms: i32);

type KageVideoHeaderCb = extern "C" fn(
    ctx: *mut c_void,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    bitrate: u32,
    profile: u32,
    codec: u8,
    hardware: bool,
    seq_ptr: *const u8,
    seq_len: usize,
);

type KageVideoPacketCb = extern "C" fn(
    ctx: *mut c_void,
    data_ptr: *const u8,
    data_len: usize,
    pts_hns: i64,
    duration_hns: i64,
    keyframe: bool,
    encode_ns: u64,
);

type KageVideoErrorCb = extern "C" fn(ctx: *mut c_void, msg_utf8: *const c_char, fatal: bool);

extern "C" {
    fn kage_mac_bridge_version() -> u32;
    fn kage_mac_uptime_hns() -> i64;
    fn kage_mac_free_disk_bytes(path_utf8: *const c_char) -> i64;
    fn kage_mac_process_rss_bytes() -> u64;
    fn kage_mac_enumerate_monitors_json() -> *mut c_char;
    fn kage_mac_free_cstring(ptr: *mut c_char);
    fn kage_mac_free_bytes(ptr: *mut u8);
    #[cfg(test)]
    fn kage_mac_vt_test_encode_nv12(
        codec: u8,
        width: u32,
        height: u32,
        bitrate_kbps: u32,
        fps: u32,
        force_key: bool,
        out_header_ptr: *mut *mut u8,
        out_header_len: *mut usize,
        out_pkt_ptr: *mut *mut u8,
        out_pkt_len: *mut usize,
        out_is_key: *mut bool,
        out_err: *mut *mut c_char,
    ) -> bool;
    fn kage_mac_video_start(
        monitor_index: u32,
        width: u32,
        height: u32,
        max_height: u32,
        target_fps: u32,
        bitrate_kbps: u32,
        codec: u8,
        performance_mode: bool,
        captures_audio: bool,
        ctx: *mut c_void,
        on_header: Option<KageVideoHeaderCb>,
        on_packet: Option<KageVideoPacketCb>,
        on_error: Option<KageVideoErrorCb>,
        out_err: *mut *mut c_char,
    ) -> *mut c_void;
    fn kage_mac_video_request_keyframe(handle: *mut c_void);
    fn kage_mac_video_set_privacy(handle: *mut c_void, paused: bool);
    fn kage_mac_video_stop(handle: *mut c_void);
    fn kage_mac_enumerate_audio_devices_json() -> *mut c_char;
    fn kage_mac_enumerate_audio_sessions_json() -> *mut c_char;
    #[cfg(test)]
    fn kage_mac_audio_test_mix_and_aac(
        in_rate: u32,
        in_channels: u32,
        sys_amp: f32,
        mic_amp: f32,
        packet_count: u32,
        out_pcm_bytes_ptr: *mut *mut u8,
        out_pcm_bytes_len: *mut usize,
        out_aac_buf_ptr: *mut *mut u8,
        out_aac_buf_len: *mut usize,
        out_err: *mut *mut c_char,
    ) -> bool;
    #[cfg(test)]
    fn kage_mac_audio_test_is_known_router(
        bundle_id_utf8: *const c_char,
        exe_name_utf8: *const c_char,
    ) -> bool;
    fn kage_mac_audio_start(
        system: bool,
        mic: bool,
        separate_tracks: bool,
        game_gain: u32,
        mic_gain: u32,
        mic_device_utf8: *const c_char,
        isolation_enabled: bool,
        isolation_mode: u8,
        isolation_targets_json_utf8: *const c_char,
        performance_mode: bool,
        ctx: *mut c_void,
        on_packet: Option<KageAudioPacketCb>,
        pcm_hook: Option<KageAudioPcmHook>,
        on_error: Option<KageAudioErrorCb>,
        on_drift: Option<KageAudioDriftCb>,
        out_err: *mut *mut c_char,
    ) -> *mut c_void;
    fn kage_mac_audio_update_gains(handle: *mut c_void, game_gain: u32, mic_gain: u32);
    fn kage_mac_audio_set_mic_device(handle: *mut c_void, mic_device_utf8: *const c_char);
    fn kage_mac_audio_update_isolation(
        handle: *mut c_void,
        enabled: bool,
        mode: u8,
        targets_json_utf8: *const c_char,
    );
    fn kage_mac_audio_stop(handle: *mut c_void);
    fn kage_mac_mp4_writer_open(
        path_utf8: *const c_char,
        codec: u8,
        width: u32,
        height: u32,
        seq_ptr: *const u8,
        seq_len: usize,
        include_audio: bool,
        include_audio_mic: bool,
        live: bool,
        out_err: *mut *mut c_char,
    ) -> *mut c_void;
    fn kage_mac_mp4_writer_end_track(handle: *mut c_void, track: u8);
    fn kage_mac_mp4_writer_is_ready(handle: *mut c_void, track: u8) -> bool;

    fn kage_mac_mp4_writer_append(
        handle: *mut c_void,
        track: u8,
        data_ptr: *const u8,
        data_len: usize,
        pts_hns: i64,
        duration_hns: i64,
        keyframe: bool,
        out_err: *mut *mut c_char,
    ) -> bool;
    fn kage_mac_mp4_writer_finish(
        handle: *mut c_void,
        cancel: bool,
        out_err: *mut *mut c_char,
    ) -> bool;
    fn kage_mac_probe_mp4(
        path_utf8: *const c_char,
        out_duration_seconds: *mut f32,
        out_width: *mut u32,
        out_height: *mut u32,
        out_fps: *mut u32,
        out_has_audio: *mut bool,
        out_err: *mut *mut c_char,
    ) -> bool;
    fn kage_mac_extract_frame(
        path_utf8: *const c_char,
        at_seconds: f32,
        max_width: u32,
        format: u8,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
        out_err: *mut *mut c_char,
    ) -> bool;
    fn kage_mac_trim_stream_copy(
        source_path_utf8: *const c_char,
        dest_path_utf8: *const c_char,
        start_seconds: f32,
        end_seconds: f32,
        out_duration_seconds: *mut f32,
        out_snapped_start_seconds: *mut f32,
        out_err: *mut *mut c_char,
    ) -> bool;
    fn kage_mac_export_fit_to_size(
        source_path_utf8: *const c_char,
        dest_path_utf8: *const c_char,
        start_seconds: f32,
        end_seconds: f32,
        out_width: u32,
        out_height: u32,
        video_bitrate_bps: u32,
        audio_bitrate_bps: u32,
        out_duration_seconds: *mut f32,
        out_actual_width: *mut u32,
        out_actual_height: *mut u32,
        out_err: *mut *mut c_char,
    ) -> bool;
    fn kage_mac_copy_files_to_clipboard(
        paths_json_utf8: *const c_char,
        out_err: *mut *mut c_char,
    ) -> bool;
    #[cfg(test)]
    fn kage_mac_read_clipboard_file_urls_json() -> *mut c_char;
    #[cfg(test)]
    fn kage_mac_test_slice_multisample_aac(out_err: *mut *mut c_char) -> bool;
    fn kage_mac_foreground_app_json() -> *mut c_char;
    fn kage_mac_power_state(
        out_on_battery: *mut bool,
        out_battery_percent: *mut u8,
        out_available_ram_bytes: *mut u64,
        out_total_ram_bytes: *mut u64,
        out_err: *mut *mut c_char,
    ) -> bool;
    fn kage_mac_has_screen_capture_permission() -> bool;
    fn kage_mac_permissions_status(out_screen: *mut u8, out_mic: *mut u8);
    fn kage_mac_request_screen_permission() -> bool;
    fn kage_mac_request_microphone_permission() -> bool;
    fn kage_mac_open_privacy_settings(kind: u8, out_err: *mut *mut c_char) -> bool;
}

unsafe fn take_owned_cstring(ptr: *mut c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    kage_mac_free_cstring(ptr);
    Some(text)
}

unsafe fn take_owned_bytes(ptr: *mut u8, len: usize) -> Vec<u8> {
    if ptr.is_null() {
        return Vec::new();
    }
    let out = if len > 0 {
        std::slice::from_raw_parts(ptr, len).to_vec()
    } else {
        Vec::new()
    };
    kage_mac_free_bytes(ptr);
    out
}

pub fn bridge_version() -> u32 {
    unsafe { kage_mac_bridge_version() }
}

pub fn uptime_hns() -> i64 {
    unsafe { kage_mac_uptime_hns() }
}

pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let mut check = path.to_path_buf();
    while !check.exists() {
        if !check.pop() {
            break;
        }
    }
    if check.as_os_str().is_empty() {
        check = PathBuf::from(".");
    }
    let path_str = check.to_str()?;
    let c_path = CString::new(path_str).ok()?;
    let bytes = unsafe { kage_mac_free_disk_bytes(c_path.as_ptr()) };
    if bytes < 0 {
        None
    } else {
        Some(bytes as u64)
    }
}

pub fn process_rss_bytes() -> u64 {
    unsafe { kage_mac_process_rss_bytes() }
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let json = unsafe { take_owned_cstring(kage_mac_enumerate_monitors_json()) };
    let Some(json) = json else {
        return Vec::new();
    };
    match serde_json::from_str::<Vec<MonitorInfo>>(&json) {
        Ok(monitors) => monitors,
        Err(e) => {
            log::warn!("[kage::macos] failed to decode monitor list: {e}");
            Vec::new()
        }
    }
}

#[cfg(test)]
pub fn vt_test_encode_nv12(
    codec: u8,
    width: u32,
    height: u32,
    bitrate_kbps: u32,
    fps: u32,
    force_key: bool,
) -> Result<(Vec<u8>, Vec<u8>, bool), String> {
    let mut header_ptr: *mut u8 = std::ptr::null_mut();
    let mut header_len: usize = 0;
    let mut pkt_ptr: *mut u8 = std::ptr::null_mut();
    let mut pkt_len: usize = 0;
    let mut is_key = false;
    let mut err_ptr: *mut c_char = std::ptr::null_mut();

    let ok = unsafe {
        kage_mac_vt_test_encode_nv12(
            codec,
            width,
            height,
            bitrate_kbps,
            fps,
            force_key,
            &mut header_ptr,
            &mut header_len,
            &mut pkt_ptr,
            &mut pkt_len,
            &mut is_key,
            &mut err_ptr,
        )
    };

    if !ok {
        unsafe {
            if !header_ptr.is_null() {
                kage_mac_free_bytes(header_ptr);
            }
            if !pkt_ptr.is_null() {
                kage_mac_free_bytes(pkt_ptr);
            }
        }
        let msg = unsafe { take_owned_cstring(err_ptr) }
            .unwrap_or_else(|| "VideoToolbox test encode failed".into());
        return Err(msg);
    }

    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }

    let header = unsafe { take_owned_bytes(header_ptr, header_len) };
    let pkt = unsafe { take_owned_bytes(pkt_ptr, pkt_len) };
    Ok((header, pkt, is_key))
}

pub struct MacVideoConfig {
    pub monitor_index: u32,
    pub width: u32,
    pub height: u32,
    pub max_height: u32,
    pub target_fps: u32,
    pub bitrate_kbps: u32,
    pub codec: u8,
    pub performance_mode: bool,
    pub captures_audio: bool,
}

pub trait MacVideoCallbacks: Send + Sync + 'static {
    fn on_header(&self, header: VideoFormatHeader, hardware: bool);
    fn on_packet(
        &self,
        data: &[u8],
        pts_hns: i64,
        duration_hns: i64,
        keyframe: bool,
        encode_ns: u64,
    );
    fn on_error(&self, message: &str, fatal: bool);
}

struct VideoCallbackCtx(Arc<dyn MacVideoCallbacks>);

extern "C" fn video_header_trampoline(
    ctx: *mut c_void,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    bitrate: u32,
    profile: u32,
    codec: u8,
    hardware: bool,
    seq_ptr: *const u8,
    seq_len: usize,
) {
    if ctx.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cb_ctx = unsafe { &*(ctx as *const VideoCallbackCtx) };
        let seq = if !seq_ptr.is_null() && seq_len > 0 {
            unsafe { std::slice::from_raw_parts(seq_ptr, seq_len) }.to_vec()
        } else {
            Vec::new()
        };
        let header = VideoFormatHeader {
            width,
            height,
            fps_num,
            fps_den,
            bitrate,
            profile,
            codec,
            sequence_header: seq,
        };
        cb_ctx.0.on_header(header, hardware);
    }));
}

extern "C" fn video_packet_trampoline(
    ctx: *mut c_void,
    data_ptr: *const u8,
    data_len: usize,
    pts_hns: i64,
    duration_hns: i64,
    keyframe: bool,
    encode_ns: u64,
) {
    if ctx.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cb_ctx = unsafe { &*(ctx as *const VideoCallbackCtx) };
        let slice = if !data_ptr.is_null() && data_len > 0 {
            unsafe { std::slice::from_raw_parts(data_ptr, data_len) }
        } else {
            &[]
        };
        cb_ctx
            .0
            .on_packet(slice, pts_hns, duration_hns, keyframe, encode_ns);
    }));
}

extern "C" fn video_error_trampoline(ctx: *mut c_void, msg_utf8: *const c_char, fatal: bool) {
    if ctx.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cb_ctx = unsafe { &*(ctx as *const VideoCallbackCtx) };
        let msg = if msg_utf8.is_null() {
            String::from("unknown macOS video capture error")
        } else {
            unsafe { CStr::from_ptr(msg_utf8) }
                .to_string_lossy()
                .into_owned()
        };
        cb_ctx.0.on_error(&msg, fatal);
    }));
}

pub struct MacVideoHandle {
    handle: *mut c_void,
    ctx_ptr: *mut VideoCallbackCtx,
}

unsafe impl Send for MacVideoHandle {}

impl MacVideoHandle {
    pub fn start(
        cfg: &MacVideoConfig,
        callbacks: Arc<dyn MacVideoCallbacks>,
    ) -> Result<Self, String> {
        let ctx_ptr = Box::into_raw(Box::new(VideoCallbackCtx(callbacks)));
        let mut err_ptr: *mut c_char = std::ptr::null_mut();

        let handle = unsafe {
            kage_mac_video_start(
                cfg.monitor_index,
                cfg.width,
                cfg.height,
                cfg.max_height,
                cfg.target_fps,
                cfg.bitrate_kbps,
                cfg.codec,
                cfg.performance_mode,
                cfg.captures_audio,
                ctx_ptr as *mut c_void,
                Some(video_header_trampoline),
                Some(video_packet_trampoline),
                Some(video_error_trampoline),
                &mut err_ptr,
            )
        };

        if handle.is_null() {
            unsafe {
                drop(Box::from_raw(ctx_ptr));
            }
            let msg = unsafe { take_owned_cstring(err_ptr) }
                .unwrap_or_else(|| "failed to start macOS video capture".into());
            return Err(msg);
        }

        if !err_ptr.is_null() {
            unsafe { kage_mac_free_cstring(err_ptr) };
        }

        Ok(Self { handle, ctx_ptr })
    }

    pub fn request_keyframe(&self) {
        if !self.handle.is_null() {
            unsafe { kage_mac_video_request_keyframe(self.handle) };
        }
    }

    pub fn set_privacy(&self, paused: bool) {
        if !self.handle.is_null() {
            unsafe { kage_mac_video_set_privacy(self.handle, paused) };
        }
    }
}

impl Drop for MacVideoHandle {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { kage_mac_video_stop(self.handle) };
            self.handle = std::ptr::null_mut();
        }
        if !self.ctx_ptr.is_null() {
            unsafe {
                drop(Box::from_raw(self.ctx_ptr));
            }
            self.ctx_ptr = std::ptr::null_mut();
        }
    }
}

pub fn enumerate_audio_devices() -> Vec<AudioDevice> {
    let json = unsafe { take_owned_cstring(kage_mac_enumerate_audio_devices_json()) };
    let Some(json) = json else {
        return Vec::new();
    };
    match serde_json::from_str::<Vec<AudioDevice>>(&json) {
        Ok(devices) => devices,
        Err(e) => {
            log::warn!("[kage::macos] failed to decode audio device list: {e}");
            Vec::new()
        }
    }
}

pub fn enumerate_audio_sessions() -> Vec<AudioSessionApp> {
    let json = unsafe { take_owned_cstring(kage_mac_enumerate_audio_sessions_json()) };
    let Some(json) = json else {
        return Vec::new();
    };
    match serde_json::from_str::<Vec<AudioSessionApp>>(&json) {
        Ok(apps) => apps,
        Err(e) => {
            log::warn!("[kage::macos] failed to decode audio session app list: {e}");
            Vec::new()
        }
    }
}

#[cfg(test)]
pub fn audio_test_mix_and_aac(
    in_rate: u32,
    in_channels: u32,
    sys_amp: f32,
    mic_amp: f32,
    packet_count: u32,
) -> Result<(Vec<f32>, Vec<Vec<u8>>), String> {
    let mut pcm_ptr: *mut u8 = std::ptr::null_mut();
    let mut pcm_len: usize = 0;
    let mut aac_ptr: *mut u8 = std::ptr::null_mut();
    let mut aac_len: usize = 0;
    let mut err_ptr: *mut c_char = std::ptr::null_mut();

    let ok = unsafe {
        kage_mac_audio_test_mix_and_aac(
            in_rate,
            in_channels,
            sys_amp,
            mic_amp,
            packet_count,
            &mut pcm_ptr,
            &mut pcm_len,
            &mut aac_ptr,
            &mut aac_len,
            &mut err_ptr,
        )
    };

    if !ok {
        unsafe {
            if !pcm_ptr.is_null() {
                kage_mac_free_bytes(pcm_ptr);
            }
            if !aac_ptr.is_null() {
                kage_mac_free_bytes(aac_ptr);
            }
        }
        let msg = unsafe { take_owned_cstring(err_ptr) }
            .unwrap_or_else(|| "AudioToolbox test mix/encode failed".into());
        return Err(msg);
    }

    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }

    let pcm_bytes = unsafe { take_owned_bytes(pcm_ptr, pcm_len) };
    let aac_packed = unsafe { take_owned_bytes(aac_ptr, aac_len) };

    if pcm_bytes.len() % 4 != 0 {
        return Err("mixed PCM byte buffer length is not 4-byte aligned".into());
    }
    let pcm: Vec<f32> = pcm_bytes
        .chunks_exact(4)
        .map(|c| f32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
        .collect();

    let mut packets = Vec::new();
    let mut cursor = 0usize;
    while cursor + 4 <= aac_packed.len() {
        let len = u32::from_ne_bytes([
            aac_packed[cursor],
            aac_packed[cursor + 1],
            aac_packed[cursor + 2],
            aac_packed[cursor + 3],
        ]) as usize;
        cursor += 4;
        if cursor + len > aac_packed.len() {
            return Err("truncated packed AAC test buffer".into());
        }
        packets.push(aac_packed[cursor..(cursor + len)].to_vec());
        cursor += len;
    }

    Ok((pcm, packets))
}

#[cfg(test)]
pub fn audio_test_is_known_router(bundle_id: &str, exe_name: &str) -> bool {
    let bid_cstr = CString::new(bundle_id).unwrap_or_else(|_| CString::new("").unwrap());
    let exe_cstr = CString::new(exe_name).unwrap_or_else(|_| CString::new("").unwrap());
    unsafe { kage_mac_audio_test_is_known_router(bid_cstr.as_ptr(), exe_cstr.as_ptr()) }
}

pub struct MacAudioConfig<'a> {
    pub system: bool,
    pub mic: bool,
    pub separate_tracks: bool,
    pub game_gain: u32,
    pub mic_gain: u32,
    pub mic_device_id: Option<&'a str>,
    pub isolation_enabled: bool,
    pub isolation_mode: u8,
    pub isolation_targets: &'a [String],
    pub performance_mode: bool,
}

pub trait MacAudioCallbacks: Send + Sync + 'static {
    fn on_packet(&self, track: u8, data: &[u8], pts_hns: i64, duration_hns: i64);
    fn on_error(&self, message: &str);
    fn on_drift(&self, drift_tenths_ms: i32);
    /// Processes captured 48 kHz stereo PCM into `out`. Empty `samples` means the source restarted.
    fn on_pcm(&self, source: PcmSource, samples: &[f32], out: &mut Vec<f32>);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcmSource {
    System,
    Mic,
}

struct AudioCallbackCtx {
    callbacks: Arc<dyn MacAudioCallbacks>,
    /// Reused output buffers, one per source. Each source has its own capture queue.
    scratch: [parking_lot::Mutex<Vec<f32>>; 2],
}

extern "C" fn audio_pcm_trampoline(
    ctx: *mut c_void,
    source: u8,
    samples: *const f32,
    count: usize,
    out: *mut f32,
    out_capacity: usize,
) -> usize {
    if ctx.is_null() || out.is_null() {
        return 0;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cb_ctx = unsafe { &*(ctx as *const AudioCallbackCtx) };
        let input = if samples.is_null() || count == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(samples, count) }
        };
        let source = if source == 0 {
            PcmSource::System
        } else {
            PcmSource::Mic
        };
        let mut scratch = cb_ctx.scratch[source as usize].lock();
        scratch.clear();
        cb_ctx.callbacks.on_pcm(source, input, &mut scratch);
        let n = scratch.len().min(out_capacity);
        unsafe { std::ptr::copy_nonoverlapping(scratch.as_ptr(), out, n) };
        n
    }))
    .unwrap_or(0)
}

extern "C" fn audio_packet_trampoline(
    ctx: *mut c_void,
    track: u8,
    data_ptr: *const u8,
    data_len: usize,
    pts_hns: i64,
    duration_hns: i64,
) {
    if ctx.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cb_ctx = unsafe { &*(ctx as *const AudioCallbackCtx) };
        let slice = if !data_ptr.is_null() && data_len > 0 {
            unsafe { std::slice::from_raw_parts(data_ptr, data_len) }
        } else {
            &[]
        };
        cb_ctx.callbacks.on_packet(track, slice, pts_hns, duration_hns);
    }));
}

extern "C" fn audio_error_trampoline(ctx: *mut c_void, msg_utf8: *const c_char) {
    if ctx.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cb_ctx = unsafe { &*(ctx as *const AudioCallbackCtx) };
        let msg = if msg_utf8.is_null() {
            String::from("unknown macOS audio capture error")
        } else {
            unsafe { CStr::from_ptr(msg_utf8) }
                .to_string_lossy()
                .into_owned()
        };
        cb_ctx.callbacks.on_error(&msg);
    }));
}

extern "C" fn audio_drift_trampoline(ctx: *mut c_void, drift_tenths_ms: i32) {
    if ctx.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cb_ctx = unsafe { &*(ctx as *const AudioCallbackCtx) };
        cb_ctx.callbacks.on_drift(drift_tenths_ms);
    }));
}

pub struct MacAudioHandle {
    handle: *mut c_void,
    ctx_ptr: *mut AudioCallbackCtx,
}

unsafe impl Send for MacAudioHandle {}

impl MacAudioHandle {
    pub fn start(
        cfg: &MacAudioConfig<'_>,
        callbacks: Arc<dyn MacAudioCallbacks>,
    ) -> Result<Self, String> {
        let mic_cstr = cfg.mic_device_id.and_then(|s| CString::new(s).ok());
        let targets_json = serde_json::to_string(cfg.isolation_targets).unwrap_or_else(|_| "[]".into());
        let targets_cstr = CString::new(targets_json).unwrap_or_else(|_| CString::new("[]").unwrap());

        let ctx_ptr = Box::into_raw(Box::new(AudioCallbackCtx {
            callbacks,
            scratch: Default::default(),
        }));
        let mut err_ptr: *mut c_char = std::ptr::null_mut();

        let handle = unsafe {
            kage_mac_audio_start(
                cfg.system,
                cfg.mic,
                cfg.separate_tracks,
                cfg.game_gain,
                cfg.mic_gain,
                mic_cstr.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
                cfg.isolation_enabled,
                cfg.isolation_mode,
                targets_cstr.as_ptr(),
                cfg.performance_mode,
                ctx_ptr as *mut c_void,
                Some(audio_packet_trampoline),
                Some(audio_pcm_trampoline),
                Some(audio_error_trampoline),
                Some(audio_drift_trampoline),
                &mut err_ptr,
            )
        };

        if handle.is_null() {
            unsafe {
                drop(Box::from_raw(ctx_ptr));
            }
            let msg = unsafe { take_owned_cstring(err_ptr) }
                .unwrap_or_else(|| "failed to start macOS audio capture".into());
            return Err(msg);
        }

        if !err_ptr.is_null() {
            unsafe { kage_mac_free_cstring(err_ptr) };
        }

        Ok(Self { handle, ctx_ptr })
    }

    pub fn update_gains(&self, game_gain: u32, mic_gain: u32) {
        if !self.handle.is_null() {
            unsafe { kage_mac_audio_update_gains(self.handle, game_gain, mic_gain) };
        }
    }

    pub fn set_mic_device(&self, device_id: Option<&str>) {
        if self.handle.is_null() {
            return;
        }
        let dev_cstr = device_id.and_then(|s| CString::new(s).ok());
        unsafe {
            kage_mac_audio_set_mic_device(
                self.handle,
                dev_cstr.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            );
        }
    }

    pub fn update_isolation(&self, enabled: bool, mode: u8, targets: &[String]) {
        if self.handle.is_null() {
            return;
        }
        let json = serde_json::to_string(targets).unwrap_or_else(|_| "[]".into());
        let json_cstr = CString::new(json).unwrap_or_else(|_| CString::new("[]").unwrap());
        unsafe {
            kage_mac_audio_update_isolation(self.handle, enabled, mode, json_cstr.as_ptr());
        }
    }
}

impl Drop for MacAudioHandle {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { kage_mac_audio_stop(self.handle) };
            self.handle = std::ptr::null_mut();
        }
        if !self.ctx_ptr.is_null() {
            unsafe {
                drop(Box::from_raw(self.ctx_ptr));
            }
            self.ctx_ptr = std::ptr::null_mut();
        }
    }
}

fn path_to_cstring(path: &Path) -> RResult<CString> {
    let s = path.to_string_lossy();
    CString::new(s.as_ref()).map_err(|_| RecorderError::Other("path contains interior NUL byte".into()))
}

unsafe fn take_err(err_ptr: *mut c_char, fallback: &str) -> RecorderError {
    let msg = take_owned_cstring(err_ptr).unwrap_or_else(|| fallback.to_string());
    RecorderError::Other(msg)
}

pub struct MacMp4Writer {
    handle: *mut c_void,
}

unsafe impl Send for MacMp4Writer {}

impl MacMp4Writer {
    /// `live` is for packets that arrive while recording, when one track can fall silent for long.
    pub fn open(
        path: &Path,
        header: &VideoFormatHeader,
        include_audio: bool,
        include_audio_mic: bool,
        live: bool,
    ) -> RResult<Self> {
        let c_path = path_to_cstring(path)?;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        let handle = unsafe {
            kage_mac_mp4_writer_open(
                c_path.as_ptr(),
                header.codec,
                header.width,
                header.height,
                header.sequence_header.as_ptr(),
                header.sequence_header.len(),
                include_audio,
                include_audio_mic,
                live,
                &mut err_ptr,
            )
        };
        if handle.is_null() {
            return Err(unsafe { take_err(err_ptr, "AVAssetWriter open failed") });
        }
        if !err_ptr.is_null() {
            unsafe { kage_mac_free_cstring(err_ptr) };
        }
        Ok(Self { handle })
    }

    pub fn is_ready(&self, track: u8) -> bool {
        if self.handle.is_null() {
            return false;
        }
        unsafe { kage_mac_mp4_writer_is_ready(self.handle, track) }
    }

    /// No more packets will come for this track.
    pub fn end_track(&mut self, track: u8) {
        if !self.handle.is_null() {
            unsafe { kage_mac_mp4_writer_end_track(self.handle, track) }
        }
    }

    pub fn append_video(
        &mut self,
        data: &[u8],
        pts_hns: i64,
        duration_hns: i64,
        keyframe: bool,
    ) -> RResult<()> {
        self.append_raw(0, data, pts_hns, duration_hns, keyframe)
    }

    pub fn append_audio(
        &mut self,
        track: u8,
        data: &[u8],
        pts_hns: i64,
        duration_hns: i64,
    ) -> RResult<()> {
        self.append_raw(track, data, pts_hns, duration_hns, true)
    }

    fn append_raw(
        &mut self,
        track: u8,
        data: &[u8],
        pts_hns: i64,
        duration_hns: i64,
        keyframe: bool,
    ) -> RResult<()> {
        if self.handle.is_null() {
            return Err(RecorderError::Other("MP4 writer already closed".into()));
        }
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        let ok = unsafe {
            kage_mac_mp4_writer_append(
                self.handle,
                track,
                data.as_ptr(),
                data.len(),
                pts_hns,
                duration_hns,
                keyframe,
                &mut err_ptr,
            )
        };
        if !ok {
            return Err(unsafe { take_err(err_ptr, "AVAssetWriter append failed") });
        }
        if !err_ptr.is_null() {
            unsafe { kage_mac_free_cstring(err_ptr) };
        }
        Ok(())
    }

    pub fn finish(mut self) -> RResult<()> {
        if self.handle.is_null() {
            return Ok(());
        }
        let handle = self.handle;
        self.handle = std::ptr::null_mut();
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        let ok = unsafe { kage_mac_mp4_writer_finish(handle, false, &mut err_ptr) };
        if !ok {
            return Err(unsafe { take_err(err_ptr, "AVAssetWriter finish failed") });
        }
        if !err_ptr.is_null() {
            unsafe { kage_mac_free_cstring(err_ptr) };
        }
        Ok(())
    }
}

impl Drop for MacMp4Writer {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            let handle = self.handle;
            self.handle = std::ptr::null_mut();
            let mut err_ptr: *mut c_char = std::ptr::null_mut();
            unsafe {
                let _ = kage_mac_mp4_writer_finish(handle, true, &mut err_ptr);
                if !err_ptr.is_null() {
                    kage_mac_free_cstring(err_ptr);
                }
            }
        }
    }
}

pub fn probe_mp4(path: &Path) -> RResult<ProbeResult> {
    let c_path = path_to_cstring(path)?;
    let mut duration_seconds: f32 = 0.0;
    let mut width: u32 = 0;
    let mut height: u32 = 0;
    let mut fps: u32 = 0;
    let mut has_audio: bool = false;
    let mut err_ptr: *mut c_char = std::ptr::null_mut();

    let ok = unsafe {
        kage_mac_probe_mp4(
            c_path.as_ptr(),
            &mut duration_seconds,
            &mut width,
            &mut height,
            &mut fps,
            &mut has_audio,
            &mut err_ptr,
        )
    };
    if !ok {
        return Err(unsafe { take_err(err_ptr, "AVURLAsset probe failed") });
    }
    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }
    Ok(ProbeResult {
        duration_seconds,
        width,
        height,
        fps,
        has_audio,
    })
}

pub fn extract_frame(
    path: &Path,
    at_seconds: f32,
    max_width: u32,
    png: bool,
) -> RResult<Vec<u8>> {
    let c_path = path_to_cstring(path)?;
    let mut out_ptr: *mut u8 = std::ptr::null_mut();
    let mut out_len: usize = 0;
    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    let format = if png { 1u8 } else { 0u8 };

    let ok = unsafe {
        kage_mac_extract_frame(
            c_path.as_ptr(),
            at_seconds,
            max_width,
            format,
            &mut out_ptr,
            &mut out_len,
            &mut err_ptr,
        )
    };
    if !ok {
        if !out_ptr.is_null() {
            unsafe { kage_mac_free_bytes(out_ptr) };
        }
        return Err(unsafe { take_err(err_ptr, "AVAssetImageGenerator frame extract failed") });
    }
    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }
    Ok(unsafe { take_owned_bytes(out_ptr, out_len) })
}

pub fn trim_stream_copy(
    source: &Path,
    dest: &Path,
    start: f32,
    end: f32,
) -> RResult<(f32, f32)> {
    let c_src = path_to_cstring(source)?;
    let c_dst = path_to_cstring(dest)?;
    let mut duration_seconds: f32 = 0.0;
    let mut snapped_start_seconds: f32 = start;
    let mut err_ptr: *mut c_char = std::ptr::null_mut();

    let ok = unsafe {
        kage_mac_trim_stream_copy(
            c_src.as_ptr(),
            c_dst.as_ptr(),
            start,
            end,
            &mut duration_seconds,
            &mut snapped_start_seconds,
            &mut err_ptr,
        )
    };
    if !ok {
        return Err(unsafe { take_err(err_ptr, "AVAssetReader/AVAssetWriter trim failed") });
    }
    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }
    Ok((duration_seconds, snapped_start_seconds))
}

pub fn export_fit_to_size_pass(
    source: &Path,
    dest: &Path,
    start: f32,
    end: f32,
    plan: FitExportPlan,
) -> RResult<(f32, u32, u32)> {
    let c_src = path_to_cstring(source)?;
    let c_dst = path_to_cstring(dest)?;
    let mut duration_seconds: f32 = 0.0;
    let mut actual_w: u32 = plan.width;
    let mut actual_h: u32 = plan.height;
    let mut err_ptr: *mut c_char = std::ptr::null_mut();

    let ok = unsafe {
        kage_mac_export_fit_to_size(
            c_src.as_ptr(),
            c_dst.as_ptr(),
            start,
            end,
            plan.width,
            plan.height,
            plan.video_bitrate_bps,
            plan.audio_bitrate_bps,
            &mut duration_seconds,
            &mut actual_w,
            &mut actual_h,
            &mut err_ptr,
        )
    };
    if !ok {
        return Err(unsafe { take_err(err_ptr, "AVAssetReader/AVAssetWriter fit export failed") });
    }
    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }
    Ok((duration_seconds, actual_w, actual_h))
}

pub fn copy_files_to_clipboard(paths: &[PathBuf]) -> Result<(), String> {
    let strs: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let json = serde_json::to_string(&strs).map_err(|e| e.to_string())?;
    let c_json = CString::new(json).map_err(|_| "clipboard path contains NUL byte".to_string())?;
    let mut err_ptr: *mut c_char = std::ptr::null_mut();

    let ok = unsafe { kage_mac_copy_files_to_clipboard(c_json.as_ptr(), &mut err_ptr) };
    if !ok {
        let msg = unsafe { take_owned_cstring(err_ptr) }
            .unwrap_or_else(|| "NSPasteboard copy failed".into());
        return Err(msg);
    }
    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }
    Ok(())
}

#[cfg(test)]
pub fn read_clipboard_file_urls() -> Vec<PathBuf> {
    let json = unsafe { take_owned_cstring(kage_mac_read_clipboard_file_urls_json()) };
    let Some(json) = json else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<String>>(&json)
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

#[cfg(test)]
pub fn test_slice_multisample_aac() -> RResult<()> {
    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    let ok = unsafe { kage_mac_test_slice_multisample_aac(&mut err_ptr) };
    if !ok {
        return Err(unsafe { take_err(err_ptr, "multi-sample AAC slice test failed") });
    }
    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }
    Ok(())
}

fn permission_code_to_str(code: u8) -> &'static str {
    match code {
        1 => "granted",
        2 => "denied",
        _ => "not-determined",
    }
}

pub fn foreground_app() -> Option<ForegroundGame> {
    let json = unsafe { take_owned_cstring(kage_mac_foreground_app_json()) }?;
    match serde_json::from_str::<ForegroundGame>(&json) {
        Ok(game) if !game.exe.trim().is_empty() => Some(game),
        Ok(_) => None,
        Err(e) => {
            log::warn!("[kage::macos] failed to decode foreground app: {e}");
            None
        }
    }
}

pub fn read_power_state() -> Result<PowerState, String> {
    let mut on_battery = false;
    let mut battery_percent = 100u8;
    let mut available_ram_bytes = 0u64;
    let mut total_ram_bytes = 0u64;
    let mut err_ptr: *mut c_char = std::ptr::null_mut();

    let ok = unsafe {
        kage_mac_power_state(
            &mut on_battery,
            &mut battery_percent,
            &mut available_ram_bytes,
            &mut total_ram_bytes,
            &mut err_ptr,
        )
    };
    if !ok {
        let msg = unsafe { take_owned_cstring(err_ptr) }
            .unwrap_or_else(|| "failed to read macOS power and RAM telemetry".into());
        return Err(msg);
    }
    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }
    Ok(PowerState {
        on_battery,
        battery_percent: battery_percent.min(100),
        available_ram_bytes,
        total_ram_bytes,
    })
}

pub fn has_screen_capture_permission() -> bool {
    unsafe { kage_mac_has_screen_capture_permission() }
}

pub fn permissions_status() -> (&'static str, &'static str) {
    let mut screen = 0u8;
    let mut mic = 0u8;
    unsafe { kage_mac_permissions_status(&mut screen, &mut mic) };
    (permission_code_to_str(screen), permission_code_to_str(mic))
}

pub fn request_screen_permission() -> bool {
    unsafe { kage_mac_request_screen_permission() }
}

pub fn request_microphone_permission() -> bool {
    unsafe { kage_mac_request_microphone_permission() }
}

pub fn open_privacy_settings(screen: bool) -> Result<(), String> {
    let kind = if screen { 0u8 } else { 1u8 };
    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    let ok = unsafe { kage_mac_open_privacy_settings(kind, &mut err_ptr) };
    if !ok {
        let msg = unsafe { take_owned_cstring(err_ptr) }
            .unwrap_or_else(|| "could not open macOS System Settings".into());
        return Err(msg);
    }
    if !err_ptr.is_null() {
        unsafe { kage_mac_free_cstring(err_ptr) };
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]
mod tests {
    use super::*;

    #[test]
    fn swift_bridge_links_and_reports_host_metrics() {
        assert_eq!(bridge_version(), 1);
        assert!(uptime_hns() >= 0);
        assert!(process_rss_bytes() > 0);
        assert!(free_disk_bytes(std::path::Path::new("/")).unwrap_or(0) > 0);
        let monitors = enumerate_monitors();
        assert!(!monitors.is_empty());
        assert!(monitors[0].width > 0 && monitors[0].height > 0);
    }

    #[test]
    fn free_disk_bytes_handles_empty_and_relative_ancestors() {
        assert_eq!(free_disk_bytes(Path::new("")), None);
        assert!(free_disk_bytes(Path::new("nonexistent-relative-subdir/clip.mp4")).unwrap_or(0) > 0);
    }
}
