//! Safe Rust FFI wrappers around KAGE's macOS Swift static library (`KageMacOS`).

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::audio::{AudioDevice, AudioSessionApp};
use super::recorder::{MonitorInfo, VideoFormatHeader};

type KageAudioPacketCb = extern "C" fn(
    ctx: *mut c_void,
    track: u8,
    data_ptr: *const u8,
    data_len: usize,
    pts_hns: i64,
    duration_hns: i64,
);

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
    #[cfg(test)]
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
}

unsafe fn take_owned_cstring(ptr: *mut c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    kage_mac_free_cstring(ptr);
    Some(text)
}

#[cfg(test)]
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
}

struct AudioCallbackCtx(Arc<dyn MacAudioCallbacks>);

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
        cb_ctx.0.on_packet(track, slice, pts_hns, duration_hns);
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
        cb_ctx.0.on_error(&msg);
    }));
}

extern "C" fn audio_drift_trampoline(ctx: *mut c_void, drift_tenths_ms: i32) {
    if ctx.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cb_ctx = unsafe { &*(ctx as *const AudioCallbackCtx) };
        cb_ctx.0.on_drift(drift_tenths_ms);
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

        let ctx_ptr = Box::into_raw(Box::new(AudioCallbackCtx(callbacks)));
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
