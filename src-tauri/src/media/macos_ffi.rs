//! Safe Rust FFI wrappers around KAGE's macOS Swift static library (`KageMacOS`).

use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};

use super::recorder::MonitorInfo;

extern "C" {
    fn kage_mac_bridge_version() -> u32;
    fn kage_mac_uptime_hns() -> i64;
    fn kage_mac_free_disk_bytes(path_utf8: *const c_char) -> i64;
    fn kage_mac_process_rss_bytes() -> u64;
    fn kage_mac_enumerate_monitors_json() -> *mut c_char;
    fn kage_mac_free_cstring(ptr: *mut c_char);
}

unsafe fn take_owned_cstring(ptr: *mut c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    kage_mac_free_cstring(ptr);
    Some(text)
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
