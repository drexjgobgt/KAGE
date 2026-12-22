//! WASAPI loopback + microphone capture, mixed and AAC-encoded into the
//! rolling ring buffer and/or direct MP4 recording stream.
//!
//! Drift tracking:
//! WASAPI hands every packet a QPC timestamp taken by the audio engine itself.
//! We convert that stamp with the same [`QpcClock`] epoch used for video, and
//! report smoothed clock-vs-PTS drift into `SharedState::audio_drift_tenths_ms`.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::denoise::{MicDenoiseConfig, MicDenoiseShared, MicMeterSnapshot, MicTestMode};
use super::recorder::{EncodedPacket, QpcClock, RecorderError, RollingRingBuffer, TrackKind};
#[cfg(any(windows, feature = "headless-sim"))]
use super::recorder::HNS_PER_SECOND;
use crate::settings::AudioIsolationMode;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSessionApp {
    pub pid: u32,
    pub exe: String,
    pub display_name: String,
    pub active: bool,
    #[serde(default)]
    pub has_audio_session: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AudioIsolationConfig {
    pub enabled: bool,
    pub mode: AudioIsolationMode,
    /// Normalized lowercase executable names (e.g. `valorant-win64-shipping.exe`).
    pub targets: Vec<String>,
    pub revision: u64,
}

impl AudioIsolationConfig {
    pub fn normalized_targets(targets: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for raw in targets {
            let trimmed = raw.trim().to_ascii_lowercase();
            if trimmed.is_empty() {
                continue;
            }
            #[cfg(windows)]
            let normalized = if trimmed.ends_with(".exe") {
                trimmed
            } else {
                format!("{trimmed}.exe")
            };
            #[cfg(not(windows))]
            let normalized = trimmed;
            if !out.contains(&normalized) {
                out.push(normalized);
            }
        }
        out
    }
}

#[cfg(all(windows, not(feature = "headless-sim")))]
pub(crate) use imp::{
    drain_endpoint, open_endpoint, open_render_endpoint_by_id, CoTaskPtr, ComGuard,
    PKEY_DEVICE_FRIENDLY_NAME,
};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u32 = 2;
pub const AAC_BYTES_PER_SECOND: u32 = 24_000; // 192 kbit/s stereo

pub fn enumerate_audio_devices() -> Vec<AudioDevice> {
    imp::enumerate_audio_devices()
}

pub fn enumerate_audio_sessions() -> Vec<AudioSessionApp> {
    imp::enumerate_audio_sessions()
}

#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]
pub(crate) fn macos_test_resample_mix_aac(
    in_rate: u32,
    in_channels: u32,
    sys_amp: f32,
    mic_amp: f32,
) -> Result<(Vec<f32>, Vec<Vec<u8>>), String> {
    macos_test_resample_mix_aac_frames(in_rate, in_channels, sys_amp, mic_amp, 4)
}

#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]
pub(crate) fn macos_test_resample_mix_aac_frames(
    in_rate: u32,
    in_channels: u32,
    sys_amp: f32,
    mic_amp: f32,
    packet_count: u32,
) -> Result<(Vec<f32>, Vec<Vec<u8>>), String> {
    crate::media::macos_ffi::audio_test_mix_and_aac(
        in_rate,
        in_channels,
        sys_amp,
        mic_amp,
        packet_count,
    )
}

pub struct AudioCapture {
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl AudioCapture {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        system: bool,
        mic: bool,
        separate_tracks: bool,
        game_gain: Arc<AtomicU32>,
        mic_gain: Arc<AtomicU32>,
        mic_device: Arc<parking_lot::RwLock<Option<String>>>,
        mic_denoise: Arc<crate::media::denoise::MicDenoiseShared>,
        isolation: Arc<parking_lot::RwLock<AudioIsolationConfig>>,
        ring: Arc<Mutex<RollingRingBuffer>>,
        ring_enabled: Arc<AtomicBool>,
        direct_tx: Arc<Mutex<Option<SyncSender<EncodedPacket>>>>,
        generation: Arc<AtomicU32>,
        status: Arc<Mutex<Option<String>>>,
        drift_tenths_ms: Arc<AtomicI32>,
        clock: Arc<QpcClock>,
        performance_mode: bool,
        privacy_gate: Arc<AtomicBool>,
        mic_test_active: Arc<AtomicBool>,
    ) -> Result<Self, RecorderError> {
        let stop = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();

        if system || mic {
            let stop_c = Arc::clone(&stop);
            let gg_c = Arc::clone(&game_gain);
            let mg_c = Arc::clone(&mic_gain);
            let md_c = Arc::clone(&mic_device);
            let denoise_c = Arc::clone(&mic_denoise);
            let iso_c = Arc::clone(&isolation);
            let ring_c = Arc::clone(&ring);
            let re_c = Arc::clone(&ring_enabled);
            let dt_c = Arc::clone(&direct_tx);
            let gen_c = Arc::clone(&generation);
            let status_c = Arc::clone(&status);
            let drift_c = Arc::clone(&drift_tenths_ms);
            let clock_c = Arc::clone(&clock);
            let gate_c = Arc::clone(&privacy_gate);
            let test_c = Arc::clone(&mic_test_active);
            let h = std::thread::Builder::new()
                .name("kage-audio".into())
                .spawn(move || {
                    imp::run(
                        system,
                        mic,
                        separate_tracks,
                        gg_c,
                        mg_c,
                        md_c,
                        denoise_c,
                        iso_c,
                        stop_c,
                        ring_c,
                        re_c,
                        dt_c,
                        gen_c,
                        status_c,
                        drift_c,
                        clock_c,
                        performance_mode,
                        gate_c,
                        test_c,
                    );
                })
                .map_err(|e| RecorderError::Other(format!("audio thread: {e}")))?;
            handles.push(h);
        } else {
            mic_denoise.reset_meter();
        }

        Ok(Self { stop, handles })
    }

    pub fn stop(self) {
        self.stop.store(true, Ordering::Release);
        for h in self.handles {
            let _ = h.join();
        }
    }
}

/// Auto-stop safety watchdog duration for live microphone monitoring (60 seconds).
const MIC_TEST_WATCHDOG_MS: u64 = 60_000;

struct RunningMicTest {
    stop: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

/// Low-latency live A/B Microphone Loopback Test controller (`Raw` vs `Processed`).
///
/// Supports instant click-free A/B switching without reopening WASAPI endpoints,
/// automatic 60-second inactivity watchdog, bounded zero-allocation audio FIFOs,
/// and strict thread/COM lifecycle cleanup.
pub struct MicTestController {
    epoch: Instant,
    active_flag: Arc<AtomicBool>,
    mode_atomic: Arc<AtomicU8>,
    test_gain: Arc<AtomicU32>,
    last_touch_ms: Arc<AtomicU64>,
    test_meter: Arc<MicDenoiseShared>,
    last_error: Arc<Mutex<Option<String>>>,
    session: Mutex<Option<RunningMicTest>>,
}

impl MicTestController {
    pub fn new(denoise_cfg: MicDenoiseConfig) -> Self {
        Self {
            epoch: Instant::now(),
            active_flag: Arc::new(AtomicBool::new(false)),
            mode_atomic: Arc::new(AtomicU8::new(MicTestMode::Off.to_u8())),
            test_gain: Arc::new(AtomicU32::new(1000)),
            last_touch_ms: Arc::new(AtomicU64::new(0)),
            test_meter: Arc::new(MicDenoiseShared::new(denoise_cfg)),
            last_error: Arc::new(Mutex::new(None)),
            session: Mutex::new(None),
        }
    }

    #[inline]
    pub fn active_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.active_flag)
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.active_flag.load(Ordering::Acquire)
    }

    pub fn set_denoise_config(&self, cfg: MicDenoiseConfig) {
        self.test_meter.store_config(cfg);
    }

    pub fn set_volume(&self, mic_volume: u32) {
        self.test_gain
            .store(mic_volume.min(100) * 10, Ordering::Release);
        self.touch_if_active();
    }

    #[inline]
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    #[inline]
    pub fn touch(&self) {
        self.last_touch_ms.store(self.now_ms(), Ordering::Release);
    }

    #[inline]
    pub fn touch_if_active(&self) {
        if self.active_flag.load(Ordering::Acquire) {
            self.touch();
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().clone()
    }

    /// Returns a live meter snapshot when Mic Test is active, or `None` when idle.
    pub fn snapshot_if_active(&self) -> Option<MicMeterSnapshot> {
        let active = self.active_flag.load(Ordering::Acquire);
        let mode = MicTestMode::from_u8(self.mode_atomic.load(Ordering::Acquire));
        if !active || mode == MicTestMode::Off {
            return None;
        }
        let mut snap = self.test_meter.snapshot_meter();
        let cfg = self.test_meter.load_config();
        snap.active = true;
        snap.denoise_active = mode == MicTestMode::Processed && cfg.any_processing_active();
        if mode == MicTestMode::Raw {
            snap.output_db = snap.input_db;
        }
        snap.test_active = true;
        snap.test_mode = mode;
        snap.test_error = self.last_error.lock().clone();
        Some(snap)
    }

    /// Starts, switches (`Processed <-> Raw`), or stops live microphone loopback monitoring.
    pub fn set_mode(
        &self,
        mode: MicTestMode,
        mic_volume: u32,
        mic_device: Arc<parking_lot::RwLock<Option<String>>>,
    ) -> Result<(), String> {
        self.test_gain
            .store(mic_volume.min(100) * 10, Ordering::Release);

        if mode == MicTestMode::Off {
            self.stop();
            return Ok(());
        }

        let mut sess_guard = self.session.lock();
        self.touch();

        // Live click-free A/B switch when the worker thread is already alive.
        if sess_guard.is_some() && self.active_flag.load(Ordering::Acquire) {
            self.mode_atomic.store(mode.to_u8(), Ordering::Release);
            return Ok(());
        }

        // Clean up any stale finished handle (e.g. after 60s auto-stop watchdog or device error).
        if let Some(old) = sess_guard.take() {
            old.stop.store(true, Ordering::Release);
            let _ = old.handle.join();
        }

        *self.last_error.lock() = None;

        let stop = Arc::new(AtomicBool::new(false));
        self.mode_atomic.store(mode.to_u8(), Ordering::Release);
        self.active_flag.store(true, Ordering::Release);

        let (init_tx, init_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);

        let epoch = self.epoch;
        let active_c = Arc::clone(&self.active_flag);
        let mode_c = Arc::clone(&self.mode_atomic);
        let gain_c = Arc::clone(&self.test_gain);
        let touch_c = Arc::clone(&self.last_touch_ms);
        let meter_c = Arc::clone(&self.test_meter);
        let err_c = Arc::clone(&self.last_error);
        let stop_c = Arc::clone(&stop);

        let handle = match std::thread::Builder::new()
            .name("kage-mic-test".into())
            .spawn(move || {
                imp::run_mic_test(
                    epoch,
                    active_c,
                    mode_c,
                    gain_c,
                    touch_c,
                    meter_c,
                    err_c,
                    mic_device,
                    stop_c,
                    init_tx,
                );
            }) {
            Ok(h) => h,
            Err(e) => {
                let msg = format!("Failed to start mic test thread: {e}");
                self.active_flag.store(false, Ordering::Release);
                self.mode_atomic
                    .store(MicTestMode::Off.to_u8(), Ordering::Release);
                self.test_meter.reset_meter();
                *self.last_error.lock() = Some(msg.clone());
                return Err(msg);
            }
        };

        // Wait briefly (~120 ms) so immediate device open errors surface synchronously.
        match init_rx.recv_timeout(Duration::from_millis(120)) {
            Ok(Ok(())) => {
                *sess_guard = Some(RunningMicTest { stop, handle });
            }
            Ok(Err(_)) => {
                stop.store(true, Ordering::Release);
                let _ = handle.join();
                self.active_flag.store(false, Ordering::Release);
                self.mode_atomic
                    .store(MicTestMode::Off.to_u8(), Ordering::Release);
                self.test_meter.reset_meter();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // Slow device activation (e.g. Bluetooth headset): keep handle tracked.
                *sess_guard = Some(RunningMicTest { stop, handle });
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                stop.store(true, Ordering::Release);
                let _ = handle.join();
                self.active_flag.store(false, Ordering::Release);
                self.mode_atomic
                    .store(MicTestMode::Off.to_u8(), Ordering::Release);
                self.test_meter.reset_meter();
                let mut err = self.last_error.lock();
                if err.is_none() {
                    *err = Some("Microphone test stopped unexpectedly.".into());
                }
            }
        }

        Ok(())
    }

    pub fn stop(&self) {
        let mut sess_guard = self.session.lock();
        self.mode_atomic
            .store(MicTestMode::Off.to_u8(), Ordering::Release);
        if let Some(running) = sess_guard.take() {
            running.stop.store(true, Ordering::Release);
            let _ = running.handle.join();
        }
        self.active_flag.store(false, Ordering::Release);
        self.test_meter.reset_meter();
        *self.last_error.lock() = None;
    }
}

impl Drop for MicTestController {
    fn drop(&mut self) {
        self.stop();
    }
}

// Windows WASAPI and AAC MFT implementation

#[cfg(all(windows, not(feature = "headless-sim")))]
mod imp {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use windows::core::Interface;
    use windows::Win32::Foundation::{CloseHandle, BOOL, E_FAIL, E_POINTER, HWND, LPARAM, S_OK};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, CoTaskMemFree, CoUninitialize,
        IAgileObject, IAgileObject_Impl, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_NORMAL,
    };
    use windows::Win32::System::Variant::VT_BLOB;
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };

    pub(crate) const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };

    /// RAII guard for COM apartment initialization. Only uninitializes if this
    /// call actually succeeded (S_OK or S_FALSE); skips on RPC_E_CHANGED_MODE.
    pub(crate) struct ComGuard(bool);
    impl ComGuard {
        pub(crate) unsafe fn init() -> Self {
            Self(CoInitializeEx(None, COINIT_MULTITHREADED).is_ok())
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    /// RAII guard for Media Foundation startup/shutdown paired with COM.
    struct MfAudioGuard;
    impl MfAudioGuard {
        unsafe fn init() -> windows::core::Result<Self> {
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)?;
            Ok(Self)
        }
    }
    impl Drop for MfAudioGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = MFShutdown();
            }
        }
    }

    /// RAII guard for `CoTaskMemAlloc`-backed pointers (`GetMixFormat`, `GetId`).
    pub(crate) struct CoTaskPtr<T>(pub(crate) *mut T);
    impl<T> Drop for CoTaskPtr<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CoTaskMemFree(Some(self.0 as *const std::ffi::c_void));
                }
            }
        }
    }

    #[allow(dead_code)]
    pub(super) fn enumerate_audio_devices() -> Vec<AudioDevice> {
        let mut devices = Vec::new();
        unsafe {
            let _com = ComGuard::init();
            let enumerator: IMMDeviceEnumerator =
                match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                    Ok(e) => e,
                    Err(_) => return devices,
                };

            let default_id = enumerator
                .GetDefaultAudioEndpoint(eCapture, eConsole)
                .ok()
                .and_then(|d| d.GetId().ok())
                .map(|pw| {
                    let _guard = CoTaskPtr(pw.0);
                    pw.to_string().unwrap_or_default()
                });

            let collection = match enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
                Ok(c) => c,
                Err(_) => return devices,
            };

            let count = collection.GetCount().unwrap_or(0);
            for i in 0..count {
                if let Ok(device) = collection.Item(i) {
                    let id = match device.GetId() {
                        Ok(pw) => {
                            let _guard = CoTaskPtr(pw.0);
                            pw.to_string().unwrap_or_default()
                        }
                        Err(_) => continue,
                    };
                    let name = device
                        .OpenPropertyStore(windows::Win32::System::Com::STGM(0))
                        .ok()
                        .and_then(|store| store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok())
                        .map(|pv| pv.to_string())
                        .unwrap_or_else(|| "Unknown Microphone".to_string());

                    let is_default = default_id.as_deref() == Some(&id);
                    devices.push(AudioDevice {
                        id,
                        name,
                        is_default,
                    });
                }
            }
        }
        devices
    }

    fn pretty_app_name(exe: &str) -> String {
        let stem = exe
            .strip_suffix(".exe")
            .unwrap_or(exe)
            .trim_end_matches("-win64-shipping")
            .trim_end_matches("_win64_shipping")
            .trim_end_matches("-win32-shipping");
        let mut chars = stem.chars();
        match chars.next() {
            Some(first) => {
                let mut s = first.to_uppercase().to_string();
                s.push_str(chars.as_str());
                s
            }
            None => exe.to_string(),
        }
    }

    struct ProcInfo {
        exe: String,
        parent_pid: u32,
    }

    unsafe fn snapshot_process_map() -> HashMap<u32, ProcInfo> {
        let mut map = HashMap::new();
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return map;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let raw = &entry.szExeFile;
                let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                let exe = String::from_utf16_lossy(&raw[..len])
                    .trim()
                    .to_ascii_lowercase();
                if !exe.is_empty() {
                    map.insert(
                        entry.th32ProcessID,
                        ProcInfo {
                            exe,
                            parent_pid: entry.th32ParentProcessID,
                        },
                    );
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
        map
    }

    /// Walks up the process tree while parent shares the same executable name,
    /// returning the root PID of multi-process apps (Chrome, Discord, Spotify, etc.).
    fn same_exe_root_pid(pid: u32, proc_map: &HashMap<u32, ProcInfo>) -> u32 {
        let Some(start) = proc_map.get(&pid) else {
            return pid;
        };
        let target_exe = &start.exe;
        let mut cur = pid;
        for _ in 0..16 {
            let Some(info) = proc_map.get(&cur) else {
                break;
            };
            let parent = info.parent_pid;
            if parent == 0 || parent == cur {
                break;
            }
            match proc_map.get(&parent) {
                Some(pinfo) if pinfo.exe == *target_exe => cur = parent,
                _ => break,
            }
        }
        cur
    }

    fn is_shell_noise_exe(exe: &str) -> bool {
        matches!(
            exe,
            "explorer.exe"
                | "textinputhost.exe"
                | "applicationframehost.exe"
                | "searchhost.exe"
                | "searchapp.exe"
                | "shellexperiencehost.exe"
                | "startmenuexperiencehost.exe"
                | "systemsettings.exe"
                | "lockapp.exe"
                | "widgets.exe"
                | "widgetservice.exe"
                | "dwm.exe"
                | "taskmgr.exe"
                | "nvidia overlay.exe"
                | "nvcontainer.exe"
                | "rtkauduservice64.exe"
                | "audiodg.exe"
                | "svchost.exe"
                | "wavessyssvc64.exe"
                | "nahimicsvc64.exe"
                | "kage.exe"
        )
    }

    fn is_known_tray_audio_app(exe: &str) -> bool {
        matches!(
            exe,
            "discord.exe"
                | "discordptb.exe"
                | "discordcanary.exe"
                | "spotify.exe"
                | "chrome.exe"
                | "msedge.exe"
                | "firefox.exe"
                | "brave.exe"
                | "opera.exe"
                | "opera_gx.exe"
                | "vivaldi.exe"
                | "vlc.exe"
                | "applemusic.exe"
                | "tidal.exe"
                | "ts3client_win64.exe"
                | "teams.exe"
                | "ms-teams.exe"
                | "zoom.exe"
                | "obs64.exe"
        )
    }

    unsafe fn collect_visible_window_apps(
        proc_map: &HashMap<u32, ProcInfo>,
        own_pid: u32,
    ) -> Vec<(u32, String, String)> {
        struct Ctx<'a> {
            proc_map: &'a HashMap<u32, ProcInfo>,
            own_pid: u32,
            out: Vec<(u32, String, String)>,
        }
        unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut Ctx<'_>);
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let mut title_buf = [0u16; 128];
            let len = GetWindowTextW(hwnd, &mut title_buf);
            if len <= 0 {
                return BOOL(1);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == ctx.own_pid {
                return BOOL(1);
            }
            if let Some(info) = ctx.proc_map.get(&pid) {
                if !is_shell_noise_exe(&info.exe) {
                    let root = same_exe_root_pid(pid, ctx.proc_map);
                    ctx.out.push((root, info.exe.clone(), pretty_app_name(&info.exe)));
                }
            }
            BOOL(1)
        }
        let mut ctx = Ctx {
            proc_map,
            own_pid,
            out: Vec::new(),
        };
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx<'_> as isize));
        ctx.out
    }

    /// Scans all active Windows audio output devices for WASAPI audio sessions
    /// (Active and Inactive), plus visible desktop applications so apps like
    /// Spotify, Discord, Chrome, and games can always be selected even before
    /// audio playback begins.
    pub(super) fn enumerate_audio_sessions() -> Vec<AudioSessionApp> {
        let mut by_exe: HashMap<String, AudioSessionApp> = HashMap::new();
        let own_pid = std::process::id();
        unsafe {
            let _com = ComGuard::init();
            let proc_map = snapshot_process_map();

            if let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            {
                let mut devices: Vec<IMMDevice> = Vec::new();
                if let Ok(collection) =
                    enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
                {
                    let dev_count = collection.GetCount().unwrap_or(0);
                    for d in 0..dev_count {
                        if let Ok(dev) = collection.Item(d) {
                            devices.push(dev);
                        }
                    }
                }
                if devices.is_empty() {
                    if let Ok(dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) {
                        devices.push(dev);
                    }
                }

                for device in devices {
                    let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                    else {
                        continue;
                    };
                    let Ok(sessions) = manager.GetSessionEnumerator() else {
                        continue;
                    };
                    let count = sessions.GetCount().unwrap_or(0);
                    for i in 0..count {
                        let Ok(ctrl) = sessions.GetSession(i) else {
                            continue;
                        };
                        let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                            continue;
                        };
                        // `IsSystemSoundsSession()` returns `S_OK` for system sounds and
                        // `S_FALSE` (which is still `.is_ok()`) for normal apps!
                        if ctrl2.IsSystemSoundsSession() == S_OK {
                            continue;
                        }
                        let Ok(pid) = ctrl2.GetProcessId() else {
                            continue;
                        };
                        if pid == 0 || pid == own_pid {
                            continue;
                        }
                        let Some(pinfo) = proc_map.get(&pid) else {
                            continue;
                        };
                        let exe = pinfo.exe.clone();
                        if is_shell_noise_exe(&exe) {
                            continue;
                        }
                        let root_pid = same_exe_root_pid(pid, &proc_map);
                        let state = ctrl.GetState().unwrap_or(AudioSessionStateInactive);
                        if state == AudioSessionStateExpired {
                            continue;
                        }
                        let active = state == AudioSessionStateActive;
                        let raw_name = ctrl
                            .GetDisplayName()
                            .ok()
                            .map(|pw| {
                                let _g = CoTaskPtr(pw.0);
                                pw.to_string().unwrap_or_default()
                            })
                            .unwrap_or_default();
                        let display_name = {
                            let trimmed = raw_name.trim();
                            if trimmed.is_empty() || trimmed.starts_with('@') {
                                pretty_app_name(&exe)
                            } else {
                                trimmed.to_string()
                            }
                        };
                        by_exe
                            .entry(exe.clone())
                            .and_modify(|existing| {
                                existing.has_audio_session = true;
                                if active && !existing.active {
                                    existing.active = true;
                                    existing.pid = root_pid;
                                }
                                if existing.display_name == pretty_app_name(&exe)
                                    && display_name != existing.display_name
                                {
                                    existing.display_name = display_name.clone();
                                }
                            })
                            .or_insert(AudioSessionApp {
                                pid: root_pid,
                                exe,
                                display_name,
                                active,
                                has_audio_session: true,
                            });
                    }
                }
            }

            // Also include visible running desktop apps (e.g. games/browsers before audio starts).
            for (root_pid, exe, display_name) in collect_visible_window_apps(&proc_map, own_pid) {
                by_exe.entry(exe.clone()).or_insert(AudioSessionApp {
                    pid: root_pid,
                    exe,
                    display_name,
                    active: false,
                    has_audio_session: false,
                });
            }

            // Include running tray/background media & voice apps (Discord, Spotify, Chrome, etc.)
            // even while minimized to the system tray before playback starts.
            for (&pid, info) in &proc_map {
                if pid != own_pid && is_known_tray_audio_app(&info.exe) {
                    let root_pid = same_exe_root_pid(pid, &proc_map);
                    by_exe.entry(info.exe.clone()).or_insert_with(|| AudioSessionApp {
                        pid: root_pid,
                        exe: info.exe.clone(),
                        display_name: pretty_app_name(&info.exe),
                        active: false,
                        has_audio_session: false,
                    });
                }
            }
        }
        let mut out: Vec<AudioSessionApp> = by_exe.into_values().collect();
        out.sort_by(|a, b| {
            b.active
                .cmp(&a.active)
                .then_with(|| b.has_audio_session.cmp(&a.has_audio_session))
                .then_with(|| {
                    a.display_name
                        .to_lowercase()
                        .cmp(&b.display_name.to_lowercase())
                })
        });
        out
    }

    #[windows::core::implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
    struct ProcessLoopbackHandler {
        tx: Mutex<Option<std::sync::mpsc::SyncSender<windows::core::Result<IAudioClient>>>>,
    }

    impl IAgileObject_Impl for ProcessLoopbackHandler_Impl {}

    impl IActivateAudioInterfaceCompletionHandler_Impl for ProcessLoopbackHandler_Impl {
        fn ActivateCompleted(
            &self,
            activateoperation: Option<&IActivateAudioInterfaceAsyncOperation>,
        ) -> windows::core::Result<()> {
            let res = match activateoperation {
                Some(op) => unsafe {
                    let mut hr = windows::core::HRESULT(0);
                    let mut unk: Option<windows::core::IUnknown> = None;
                    op.GetActivateResult(&mut hr, &mut unk)?;
                    hr.ok()?;
                    unk.ok_or_else(|| windows::core::Error::from(E_FAIL))?
                        .cast::<IAudioClient>()
                },
                None => Err(windows::core::Error::from(E_POINTER)),
            };
            if let Some(tx) = self.tx.lock().take() {
                let _ = tx.send(res);
            }
            Ok(())
        }
    }

    /// Opens a Windows 10/11 Process Loopback `Endpoint` targeting `pid`'s process tree
    /// (`include_tree = true` captures ONLY that process tree; `false` captures all desktop
    /// audio EXCEPT that process tree).
    pub(super) unsafe fn open_process_loopback_endpoint(
        pid: u32,
        include_tree: bool,
    ) -> windows::core::Result<Endpoint> {
        let params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: if include_tree {
                        PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                    } else {
                        PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                    },
                },
            },
        };
        let blob_size = std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>();
        let raw_mem = CoTaskMemAlloc(blob_size) as *mut AUDIOCLIENT_ACTIVATION_PARAMS;
        if raw_mem.is_null() {
            return Err(windows::core::Error::from(E_FAIL));
        }
        std::ptr::write(raw_mem, params);

        let mut raw_pv: windows_core::imp::PROPVARIANT = std::mem::zeroed();
        raw_pv.Anonymous.Anonymous.vt = VT_BLOB.0;
        raw_pv.Anonymous.Anonymous.Anonymous.blob = windows_core::imp::BLOB {
            cbSize: blob_size as u32,
            pBlobData: raw_mem as *mut u8,
        };
        // `PROPVARIANT::drop` runs `PropVariantClear`, which calls `CoTaskMemFree` on `pBlobData`.
        let prop = windows::core::PROPVARIANT::from_raw(raw_pv);

        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let handler: IActivateAudioInterfaceCompletionHandler = ProcessLoopbackHandler {
            tx: Mutex::new(Some(tx)),
        }
        .into();

        let _op = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&prop as *const windows::core::PROPVARIANT),
            &handler,
        )?;

        let client = rx
            .recv_timeout(std::time::Duration::from_millis(1500))
            .map_err(|_| windows::core::Error::from(E_FAIL))??;

        // Process loopback clients do not implement `GetMixFormat()`; specify 48 kHz stereo f32.
        let wf = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * CHANNELS * 4,
            nBlockAlign: (CHANNELS * 4) as u16,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 20_0000, 0, &wf, None)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        Ok(Endpoint {
            client,
            capture,
            channels: CHANNELS,
            rate: SAMPLE_RATE,
            float: true,
            bits: 32,
            resample_phase: 0.0,
            prev_frame: [0.0, 0.0],
            has_prev: false,
            temp_stereo: Vec::new(),
            temp_i16: Vec::new(),
        })
    }

    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: windows::core::GUID =
        windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

    pub(crate) struct Endpoint {
        pub(crate) client: IAudioClient,
        pub(crate) capture: IAudioCaptureClient,
        pub(super) channels: u32,
        pub(super) rate: u32,
        pub(super) float: bool,
        pub(super) bits: u32,
        pub(super) resample_phase: f64,
        pub(super) prev_frame: [f32; 2],
        pub(super) has_prev: bool,
        pub(super) temp_stereo: Vec<f32>,
        pub(super) temp_i16: Vec<f32>,
    }

    pub(crate) unsafe fn open_endpoint(
        loopback: bool,
        device_id: Option<&str>,
    ) -> windows::core::Result<Endpoint> {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = if loopback {
            enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?
        } else if let Some(id) = device_id.filter(|s| !s.is_empty() && *s != "default") {
            let hstring = windows::core::HSTRING::from(id);
            match enumerator.GetDevice(&hstring) {
                Ok(d) => d,
                Err(e) => {
                    log::warn!(
                        "[kage::audio] specific capture device '{id}' not found ({e}), falling back to default"
                    );
                    enumerator
                        .GetDefaultAudioEndpoint(eCapture, eConsole)
                        .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications))?
                }
            }
        } else {
            enumerator
                .GetDefaultAudioEndpoint(eCapture, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications))?
        };

        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let mix = client.GetMixFormat()?;
        let _mix_guard = CoTaskPtr(mix);
        let wf = &*mix;

        let flags = if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        } else {
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        };

        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            20_0000, // 20 ms buffer in 100 ns units
            0,
            mix,
            None,
        )?;

        let capture: IAudioCaptureClient = client.GetService()?;
        let channels = wf.nChannels as u32;
        let rate = wf.nSamplesPerSec;
        let bits = wf.wBitsPerSample as u32;

        let float = if wf.wFormatTag == 0xFFFE {
            if (wf.cbSize as usize) < 22 {
                false
            } else {
                let ext = mix as *const WAVEFORMATEXTENSIBLE;
                let subformat = std::ptr::addr_of!((*ext).SubFormat).read_unaligned();
                subformat == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
            }
        } else {
            wf.wFormatTag == 3
        };

        client.Start()?;

        Ok(Endpoint {
            client,
            capture,
            channels,
            rate,
            float,
            bits,
            resample_phase: 0.0,
            prev_frame: [0.0, 0.0],
            has_prev: false,
            temp_stereo: Vec::new(),
            temp_i16: Vec::new(),
        })
    }

    fn resample_stereo(
        src: &[f32],
        in_rate: u32,
        out_rate: u32,
        phase: &mut f64,
        prev_frame: &mut [f32; 2],
        has_prev: &mut bool,
        out: &mut Vec<f32>,
    ) {
        if in_rate == out_rate || src.is_empty() {
            if let Some(last) = src.chunks_exact(2).last() {
                *prev_frame = [last[0], last[1]];
                *has_prev = true;
            }
            out.extend_from_slice(src);
            return;
        }
        let in_frames = src.len() / 2;
        if in_frames == 0 {
            return;
        }
        let ratio = in_rate as f64 / out_rate as f64;
        let mut p = *phase;
        if *has_prev {
            while p < in_frames as f64 {
                let idx = p.floor() as usize;
                let frac = (p - idx as f64) as f32;
                let (l0, r0) = if idx == 0 {
                    (prev_frame[0], prev_frame[1])
                } else {
                    let k = (idx - 1) * 2;
                    (src[k], src[k + 1])
                };
                let (l1, r1) = if idx < in_frames {
                    let k = idx * 2;
                    (src[k], src[k + 1])
                } else {
                    let k = (in_frames - 1) * 2;
                    (src[k], src[k + 1])
                };
                out.push(l0 + (l1 - l0) * frac);
                out.push(r0 + (r1 - r0) * frac);
                p += ratio;
            }
            *phase = (p - in_frames as f64).max(0.0);
        } else if in_frames >= 2 {
            while p < (in_frames - 1) as f64 {
                let idx = p.floor() as usize;
                let frac = (p - idx as f64) as f32;
                let i0 = idx * 2;
                let i1 = (idx + 1) * 2;
                out.push(src[i0] + (src[i1] - src[i0]) * frac);
                out.push(src[i0 + 1] + (src[i1 + 1] - src[i0 + 1]) * frac);
                p += ratio;
            }
            *phase = (p - (in_frames - 1) as f64).max(0.0);
        }
        let last = (in_frames - 1) * 2;
        *prev_frame = [src[last], src[last + 1]];
        *has_prev = true;
    }

    pub(crate) unsafe fn drain_endpoint(
        ep: &mut Endpoint,
        out: &mut Vec<f32>,
        qpc_first: &mut Option<i64>,
    ) -> bool {
        loop {
            let packet = match ep.capture.GetNextPacketSize() {
                Ok(p) => p,
                Err(e) => {
                    log::warn!(
                        "[kage::audio] GetNextPacketSize failed (device may be reset/disconnected): {e}"
                    );
                    return false;
                }
            };
            if packet == 0 {
                return true;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            let mut dev_pos = 0u64;
            let mut qpc = 0u64;
            if let Err(e) = ep.capture.GetBuffer(
                &mut data,
                &mut frames,
                &mut flags,
                Some(&mut dev_pos),
                Some(&mut qpc),
            ) {
                log::warn!("[kage::audio] GetBuffer failed: {e}");
                return false;
            }
            if qpc_first.is_none() && qpc != 0 {
                *qpc_first = Some(qpc as i64);
            }

            let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
            let n = frames as usize * ep.channels as usize;
            let frames_channels = frames as usize * CHANNELS as usize;

            if n == 0 || ep.channels == 0 {
                let _ = ep.capture.ReleaseBuffer(frames);
                continue;
            }

            let decode_samples = |dst: &mut Vec<f32>| {
                dst.clear();
                if ep.float && ep.bits == 32 {
                    let src = data as *const f32;
                    for i in 0..n {
                        dst.push(std::ptr::read_unaligned(src.add(i)));
                    }
                } else if !ep.float && ep.bits == 16 {
                    let src = data as *const i16;
                    for i in 0..n {
                        dst.push(std::ptr::read_unaligned(src.add(i)) as f32 / 32768.0);
                    }
                } else if !ep.float && ep.bits == 24 {
                    for i in 0..n {
                        let off = i * 3;
                        let b0 = *data.add(off) as i32;
                        let b1 = (*data.add(off + 1) as i32) << 8;
                        let b2 = ((*data.add(off + 2) as i8) as i32) << 16;
                        dst.push((b0 | b1 | b2) as f32 / 8_388_608.0);
                    }
                } else if !ep.float && ep.bits == 32 {
                    let src = data as *const i32;
                    for i in 0..n {
                        dst.push(std::ptr::read_unaligned(src.add(i)) as f32 / 2_147_483_648.0);
                    }
                } else {
                    dst.resize(n, 0.0);
                }
            };

            if ep.rate == SAMPLE_RATE {
                if silent || data.is_null() {
                    out.resize(out.len() + frames_channels, 0.0);
                } else {
                    decode_samples(&mut ep.temp_i16);
                    downmix(&ep.temp_i16, ep.channels, out);
                }
            } else {
                ep.temp_stereo.clear();
                if silent || data.is_null() {
                    ep.temp_stereo.resize(frames_channels, 0.0);
                } else {
                    decode_samples(&mut ep.temp_i16);
                    downmix(&ep.temp_i16, ep.channels, &mut ep.temp_stereo);
                }
                resample_stereo(
                    &ep.temp_stereo,
                    ep.rate,
                    SAMPLE_RATE,
                    &mut ep.resample_phase,
                    &mut ep.prev_frame,
                    &mut ep.has_prev,
                    out,
                );
            }
            let _ = ep.capture.ReleaseBuffer(frames);
        }
    }

    fn downmix(src: &[f32], channels: u32, out: &mut Vec<f32>) {
        match channels {
            0 => {}
            1 => {
                for s in src {
                    out.push(*s);
                    out.push(*s);
                }
            }
            2 => out.extend_from_slice(src),
            n => {
                let n = n as usize;
                for frame in src.chunks_exact(n) {
                    let c = frame.get(2).copied().unwrap_or(0.0) * 0.707;
                    let l = frame[0] + c + frame.get(4).copied().unwrap_or(0.0) * 0.707;
                    let r = frame[1] + c + frame.get(5).copied().unwrap_or(0.0) * 0.707;
                    out.push(l.clamp(-1.0, 1.0));
                    out.push(r.clamp(-1.0, 1.0));
                }
            }
        }
    }

    /// Media Foundation AAC encoder MFT wrapper (PCM16 stereo 48 kHz -> AAC-LC).
    /// Preallocates its output buffer/sample so steady-state encoding creates
    /// zero per-frame COM heap allocations, and releases `ManuallyDrop` outputs
    /// on *every* exit path of `ProcessOutput` (including `NEED_MORE_INPUT`).
    struct AacEncoder {
        transform: IMFTransform,
        in_buf: IMFMediaBuffer,
        in_sample: IMFSample,
        in_cap: u32,
        out_buf: IMFMediaBuffer,
        out_sample: IMFSample,
        out_cap: u32,
    }

    impl AacEncoder {
        unsafe fn new() -> windows::core::Result<Self> {
            let transform: IMFTransform = CoCreateInstance(
                &AACMFTEncoder,
                None,
                windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
            )?;

            let in_type = MFCreateMediaType()?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            in_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)?;
            in_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
            in_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            in_type.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, CHANNELS * 2)?;
            in_type.SetUINT32(
                &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                SAMPLE_RATE * CHANNELS * 2,
            )?;

            let out_type = MFCreateMediaType()?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            out_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)?;
            out_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
            out_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            out_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AAC_BYTES_PER_SECOND)?;
            out_type.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            out_type.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;

            transform.SetOutputType(0, &out_type, 0)?;
            transform.SetInputType(0, &in_type, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            let in_cap = 1024 * CHANNELS * 2;
            let in_buf = MFCreateMemoryBuffer(in_cap)?;
            let in_sample = MFCreateSample()?;
            in_sample.AddBuffer(&in_buf)?;

            let out_cap = transform
                .GetOutputStreamInfo(0)
                .map(|i| i.cbSize.max(4096))
                .unwrap_or(4096);
            let out_buf = MFCreateMemoryBuffer(out_cap)?;
            let out_sample = MFCreateSample()?;
            out_sample.AddBuffer(&out_buf)?;

            Ok(Self {
                transform,
                in_buf,
                in_sample,
                in_cap,
                out_buf,
                out_sample,
                out_cap,
            })
        }

        unsafe fn encode(
            &mut self,
            pcm: &[i16],
            pts_hns: i64,
            mut sink: impl FnMut(&[u8], i64, i64),
        ) -> windows::core::Result<()> {
            let bytes = (pcm.len() * 2) as u32;
            if bytes > self.in_cap {
                self.in_buf = MFCreateMemoryBuffer(bytes)?;
                self.in_sample = MFCreateSample()?;
                self.in_sample.AddBuffer(&self.in_buf)?;
                self.in_cap = bytes;
            }
            let mut ptr: *mut u8 = std::ptr::null_mut();
            self.in_buf.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, ptr, bytes as usize);
            self.in_buf.Unlock()?;
            self.in_buf.SetCurrentLength(bytes)?;

            let duration =
                (pcm.len() as i64 / CHANNELS as i64) * HNS_PER_SECOND / SAMPLE_RATE as i64;
            self.in_sample.SetSampleTime(pts_hns)?;
            self.in_sample.SetSampleDuration(duration)?;
            self.transform.ProcessInput(0, &self.in_sample, 0)?;

            loop {
                let mut status = 0u32;
                let info = self.transform.GetOutputStreamInfo(0)?;
                let needed = info.cbSize.max(4096);
                if needed > self.out_cap {
                    self.out_buf = MFCreateMemoryBuffer(needed)?;
                    self.out_sample = MFCreateSample()?;
                    self.out_sample.AddBuffer(&self.out_buf)?;
                    self.out_cap = needed;
                }
                let _ = self.out_buf.SetCurrentLength(0);

                let mut out = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(Some(self.out_sample.clone())),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                }];

                let result = self.transform.ProcessOutput(0, &mut out, &mut status);
                // Return COM refs lent to MFT on every exit path, including NEED_MORE_INPUT.
                drop(std::mem::ManuallyDrop::take(&mut out[0].pSample));
                drop(std::mem::ManuallyDrop::take(&mut out[0].pEvents));
                match result {
                    Ok(()) => {}
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(e) => return Err(e),
                }

                let t = self.out_sample.GetSampleTime().unwrap_or(pts_hns);
                let d = self.out_sample.GetSampleDuration().unwrap_or(duration);
                let contiguous = self.out_sample.ConvertToContiguousBuffer()?;
                let mut p: *mut u8 = std::ptr::null_mut();
                let mut cur = 0u32;
                contiguous.Lock(&mut p, None, Some(&mut cur))?;
                if cur > 0 && !p.is_null() {
                    let payload = std::slice::from_raw_parts(p, cur as usize);
                    sink(payload, t, d);
                }
                let _ = contiguous.Unlock();
            }
        }
    }

    impl Drop for AacEncoder {
        fn drop(&mut self) {
            unsafe {
                let _ = self
                    .transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                let _ = self
                    .transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            }
        }
    }

    unsafe fn open_reported(
        loopback: bool,
        device_id: Option<&str>,
        status: &Mutex<Option<String>>,
    ) -> Result<Option<Endpoint>, ()> {
        match open_endpoint(loopback, device_id) {
            Ok(ep) => Ok(Some(ep)),
            Err(e) => {
                let msg = if loopback {
                    format!("system audio loopback unavailable: {e}")
                } else {
                    format!("microphone unavailable: {e}")
                };
                *status.lock() = Some(msg.clone());
                log::warn!("[kage::audio] {msg}");
                Err(())
            }
        }
    }

    struct IsolatedEndpoint {
        pid: u32,
        include_tree: bool,
        endpoint: Endpoint,
        scratch: Vec<f32>,
    }

    /// Resolves which `(pid, include_tree)` process-loopback targets should be open
    /// right now for `cfg`. Targets each app's root process PID so Windows
    /// `*_TARGET_PROCESS_TREE` covers multi-process apps (Chrome, Discord, Spotify).
    /// Returns `None` when Exclude mode has 0 running excluded apps (meaning normal
    /// desktop loopback can be used with zero overhead).
    unsafe fn resolve_isolation_targets(cfg: &AudioIsolationConfig) -> Option<Vec<(u32, bool)>> {
        const MAX_HANDLES: usize = 8;
        let targets: HashSet<String> = AudioIsolationConfig::normalized_targets(&cfg.targets)
            .into_iter()
            .collect();
        let sessions = enumerate_audio_sessions();
        let proc_map = snapshot_process_map();
        let own_pid = std::process::id();

        let root_pids_for_exe = |exe_name: &str| -> Vec<u32> {
            let mut roots: Vec<u32> = proc_map
                .iter()
                .filter(|(&pid, info)| pid != own_pid && info.exe == exe_name)
                .map(|(&pid, _)| same_exe_root_pid(pid, &proc_map))
                .collect();
            roots.sort_unstable();
            roots.dedup();
            roots
        };

        match cfg.mode {
            AudioIsolationMode::Include => {
                if targets.is_empty() {
                    return Some(Vec::new());
                }
                let mut picked: Vec<(u32, bool)> = Vec::new();
                let mut seen_pids: HashSet<u32> = HashSet::new();

                // First attach root PIDs for targets that already have audio sessions.
                for s in &sessions {
                    if s.has_audio_session && targets.contains(&s.exe) {
                        for rpid in root_pids_for_exe(&s.exe) {
                            if seen_pids.insert(rpid) {
                                picked.push((rpid, true));
                                if picked.len() >= MAX_HANDLES {
                                    return Some(picked);
                                }
                            }
                        }
                    }
                }
                // Also attach root PIDs for any running target process even before sound starts.
                let mut sorted_targets: Vec<&String> = targets.iter().collect();
                sorted_targets.sort();
                for exe in sorted_targets {
                    for rpid in root_pids_for_exe(exe) {
                        if seen_pids.insert(rpid) {
                            picked.push((rpid, true));
                            if picked.len() >= MAX_HANDLES {
                                return Some(picked);
                            }
                        }
                    }
                }
                Some(picked)
            }
            AudioIsolationMode::Exclude => {
                if targets.is_empty() {
                    return None;
                }
                let mut excluded_roots: Vec<u32> = Vec::new();
                let mut sorted_targets: Vec<&String> = targets.iter().collect();
                sorted_targets.sort();
                for exe in sorted_targets {
                    for rpid in root_pids_for_exe(exe) {
                        if !excluded_roots.contains(&rpid) {
                            excluded_roots.push(rpid);
                        }
                    }
                }
                if excluded_roots.is_empty() {
                    // None of the excluded apps are running -> standard desktop loopback.
                    return None;
                }
                if excluded_roots.len() == 1 {
                    return Some(vec![(excluded_roots[0], false)]);
                }
                // Multiple distinct apps/trees excluded: capture all OTHER active audio sessions.
                let mut included: Vec<(u32, bool)> = Vec::new();
                let mut seen_pids: HashSet<u32> = HashSet::new();
                for s in &sessions {
                    if s.has_audio_session && !targets.contains(&s.exe) && seen_pids.insert(s.pid) {
                        included.push((s.pid, true));
                        if included.len() >= MAX_HANDLES {
                            break;
                        }
                    }
                }
                if included.is_empty() {
                    Some(vec![(excluded_roots[0], false)])
                } else {
                    Some(included)
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn emit_encoded_track(
        enc: &mut AacEncoder,
        pcm: &[i16],
        pts: i64,
        track: TrackKind,
        ring: &Arc<Mutex<RollingRingBuffer>>,
        ring_enabled: &Arc<AtomicBool>,
        direct_tx: &Arc<Mutex<Option<SyncSender<EncodedPacket>>>>,
        generation: &Arc<AtomicU32>,
    ) {
        let use_ring = ring_enabled.load(Ordering::Acquire);
        let direct_sender = direct_tx.lock().clone();
        if !use_ring && direct_sender.is_none() {
            return;
        }
        let gen = generation.load(Ordering::Acquire);
        if let Err(e) = enc.encode(pcm, pts, |payload, t, d| {
            let pkt = EncodedPacket {
                track,
                data: Arc::from(payload),
                pts_hns: t,
                duration_hns: d,
                keyframe: true,
                generation: gen,
            };
            if let Some(tx) = direct_sender.as_ref() {
                if use_ring {
                    let _ = tx.try_send(pkt.clone());
                } else {
                    let _ = tx.try_send(pkt);
                    return;
                }
            }
            if use_ring {
                ring.lock().push(pkt);
            }
        }) {
            log::warn!("[kage::audio] AAC encode error ({track:?}): {e}");
        }
    }

    pub(crate) struct RenderEndpoint {
        pub(crate) client: IAudioClient,
        pub(crate) render: IAudioRenderClient,
        pub(crate) buffer_frames: u32,
    }

    pub(crate) unsafe fn open_render_endpoint_by_id(
        id: Option<&str>,
    ) -> windows::core::Result<RenderEndpoint> {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = if let Some(dev_id) = id.filter(|s| !s.is_empty() && *s != "default") {
            let hstring = windows::core::HSTRING::from(dev_id);
            enumerator.GetDevice(&hstring)?
        } else {
            enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia))?
        };
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

        let wf = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * CHANNELS * 4,
            nBlockAlign: (CHANNELS * 4) as u16,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags =
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            30_0000, // 30 ms buffer in 100 ns units
            0,
            &wf,
            None,
        )?;
        let buffer_frames = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;

        // Prefill 10 ms silence cushion so playback starts cleanly without underrun pops.
        let prefill = (SAMPLE_RATE / 100).min(buffer_frames);
        if prefill > 0 {
            if let Ok(ptr) = render.GetBuffer(prefill) {
                if !ptr.is_null() {
                    std::ptr::write_bytes(ptr, 0, prefill as usize * CHANNELS as usize * 4);
                }
                let _ = render.ReleaseBuffer(prefill, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
            }
        }

        client.Start()?;
        Ok(RenderEndpoint {
            client,
            render,
            buffer_frames,
        })
    }

    unsafe fn open_render_endpoint() -> windows::core::Result<RenderEndpoint> {
        open_render_endpoint_by_id(None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_mic_test(
        epoch: Instant,
        active_flag: Arc<AtomicBool>,
        mode_atomic: Arc<AtomicU8>,
        test_gain: Arc<AtomicU32>,
        last_touch_ms: Arc<AtomicU64>,
        test_meter: Arc<MicDenoiseShared>,
        last_error: Arc<Mutex<Option<String>>>,
        mic_device: Arc<parking_lot::RwLock<Option<String>>>,
        stop: Arc<AtomicBool>,
        init_tx: std::sync::mpsc::SyncSender<Result<(), String>>,
    ) {
        const RENDER_FIFO_CAP: usize = 4800 * 2; // 100 ms stereo @ 48 kHz
        const RENDER_FIFO_MAX_LATENCY: usize = 2880 * 2; // 60 ms stereo @ 48 kHz

        unsafe {
            let _com = ComGuard::init();

            let mut current_mic_id = mic_device.read().clone();
            let mut mic_ep = match open_endpoint(false, current_mic_id.as_deref()) {
                Ok(ep) => ep,
                Err(e) => {
                    let msg = format!("Microphone unavailable: {e}");
                    *last_error.lock() = Some(msg.clone());
                    active_flag.store(false, Ordering::Release);
                    mode_atomic.store(MicTestMode::Off.to_u8(), Ordering::Release);
                    test_meter.reset_meter();
                    let _ = init_tx.send(Err(msg));
                    return;
                }
            };

            let mut render_ep = match open_render_endpoint() {
                Ok(ep) => ep,
                Err(e) => {
                    let _ = mic_ep.client.Stop();
                    let msg = format!("Speaker/headphone output unavailable: {e}");
                    *last_error.lock() = Some(msg.clone());
                    active_flag.store(false, Ordering::Release);
                    mode_atomic.store(MicTestMode::Off.to_u8(), Ordering::Release);
                    test_meter.reset_meter();
                    let _ = init_tx.send(Err(msg));
                    return;
                }
            };

            let _ = init_tx.send(Ok(()));

            let initial_mode = MicTestMode::from_u8(mode_atomic.load(Ordering::Acquire));
            let mut raw_scratch: Vec<f32> = Vec::with_capacity(4096);
            let mut proc_out: Vec<f32> = Vec::with_capacity(4096);
            let mut raw_aligned: Vec<f32> = Vec::with_capacity(4096);
            let mut render_fifo: Vec<f32> = Vec::with_capacity(RENDER_FIFO_CAP);
            let mut processor = crate::media::denoise::MicDenoiseProcessor::new();
            let mut blender = crate::media::denoise::MicAbBlender::new(initial_mode);
            let mut dummy_qpc: Option<i64> = None;

            while !stop.load(Ordering::Acquire) {
                let now_ms = epoch.elapsed().as_millis() as u64;
                let last_touch = last_touch_ms.load(Ordering::Acquire);
                if now_ms.saturating_sub(last_touch) >= MIC_TEST_WATCHDOG_MS {
                    log::info!(
                        "[kage::mic-test] auto-stopping mic test after 60s inactivity watchdog"
                    );
                    break;
                }

                let mode = MicTestMode::from_u8(mode_atomic.load(Ordering::Acquire));
                if mode == MicTestMode::Off {
                    break;
                }

                let requested_mic_id = mic_device.read().clone();
                if requested_mic_id != current_mic_id {
                    current_mic_id = requested_mic_id;
                    let _ = mic_ep.client.Stop();
                    processor.reset(&test_meter);
                    blender.reset(mode);
                    render_fifo.clear();
                    match open_endpoint(false, current_mic_id.as_deref()) {
                        Ok(ep) => mic_ep = ep,
                        Err(e) => {
                            *last_error.lock() = Some(format!("Microphone unavailable: {e}"));
                            break;
                        }
                    }
                }

                raw_scratch.clear();
                if !drain_endpoint(&mut mic_ep, &mut raw_scratch, &mut dummy_qpc) {
                    let _ = mic_ep.client.Stop();
                    processor.reset(&test_meter);
                    blender.reset(mode);
                    render_fifo.clear();
                    match open_endpoint(false, current_mic_id.as_deref()) {
                        Ok(ep) => mic_ep = ep,
                        Err(e) => {
                            *last_error.lock() = Some(format!("Microphone disconnected: {e}"));
                            break;
                        }
                    }
                }

                if !raw_scratch.is_empty() {
                    let mg = test_gain.load(Ordering::Acquire) as f32 * 0.001;
                    if mg != 1.0 {
                        for s in &mut raw_scratch {
                            *s = (*s * mg).clamp(-1.0, 1.0);
                        }
                    }
                    proc_out.clear();
                    raw_aligned.clear();
                    processor.process_stereo_with_raw(
                        &raw_scratch,
                        &test_meter,
                        &mut proc_out,
                        &mut raw_aligned,
                    );
                    if !proc_out.is_empty() {
                        blender.blend_into_fifo(
                            &proc_out,
                            &raw_aligned,
                            mode,
                            &mut render_fifo,
                            RENDER_FIFO_MAX_LATENCY,
                        );
                    }
                }

                if !render_fifo.is_empty() {
                    match render_ep.client.GetCurrentPadding() {
                        Ok(padding) => {
                            let avail_frames =
                                render_ep.buffer_frames.saturating_sub(padding) as usize;
                            let queued_frames = render_fifo.len() / 2;
                            let frames_to_write = avail_frames.min(queued_frames);
                            if frames_to_write > 0 {
                                match render_ep.render.GetBuffer(frames_to_write as u32) {
                                    Ok(ptr) => {
                                        let samples = frames_to_write * 2;
                                        if !ptr.is_null() {
                                            std::ptr::copy_nonoverlapping(
                                                render_fifo.as_ptr() as *const u8,
                                                ptr,
                                                samples * std::mem::size_of::<f32>(),
                                            );
                                        }
                                        let _ = render_ep
                                            .render
                                            .ReleaseBuffer(frames_to_write as u32, 0);
                                        let leftover = render_fifo.len() - samples;
                                        if leftover > 0 {
                                            render_fifo.copy_within(samples.., 0);
                                        }
                                        render_fifo.truncate(leftover);
                                    }
                                    Err(e) => {
                                        let _ = render_ep.client.Stop();
                                        match open_render_endpoint() {
                                            Ok(ep) => render_ep = ep,
                                            Err(re) => {
                                                *last_error.lock() = Some(format!(
                                                    "Audio output error ({e}; reopen: {re})"
                                                ));
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            let _ = render_ep.client.Stop();
                            match open_render_endpoint() {
                                Ok(ep) => render_ep = ep,
                                Err(re) => {
                                    *last_error.lock() = Some(format!(
                                        "Audio output lost ({e}; reopen: {re})"
                                    ));
                                    break;
                                }
                            }
                        }
                    }
                }

                std::thread::sleep(Duration::from_millis(5));
            }

            let _ = mic_ep.client.Stop();
            let _ = render_ep.client.Stop();
            processor.reset(&test_meter);
            active_flag.store(false, Ordering::Release);
            mode_atomic.store(MicTestMode::Off.to_u8(), Ordering::Release);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        system: bool,
        mic: bool,
        separate_tracks: bool,
        game_gain: Arc<AtomicU32>,
        mic_gain: Arc<AtomicU32>,
        mic_device: Arc<parking_lot::RwLock<Option<String>>>,
        mic_denoise: Arc<crate::media::denoise::MicDenoiseShared>,
        isolation: Arc<parking_lot::RwLock<AudioIsolationConfig>>,
        stop: Arc<AtomicBool>,
        ring: Arc<Mutex<RollingRingBuffer>>,
        ring_enabled: Arc<AtomicBool>,
        direct_tx: Arc<Mutex<Option<SyncSender<EncodedPacket>>>>,
        generation: Arc<AtomicU32>,
        status: Arc<Mutex<Option<String>>>,
        drift_tenths_ms: Arc<AtomicI32>,
        clock: Arc<QpcClock>,
        performance_mode: bool,
        privacy_gate: Arc<AtomicBool>,
        mic_test_active: Arc<AtomicBool>,
    ) {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);

            let poll_ms: u64 = if performance_mode { 10 } else { 8 };
            let split_tracks = separate_tracks && system && mic;

            let _com = ComGuard::init();
            let _mf = match MfAudioGuard::init() {
                Ok(m) => m,
                Err(_) => {
                    *status.lock() = Some("Media Foundation failed to start".into());
                    return;
                }
            };

            let mut loopback: Option<Endpoint> = None;
            let mut iso_endpoints: Vec<IsolatedEndpoint> = Vec::new();
            let mut iso_unsupported = false;
            let mut iso_use_default_fallback = false;
            let mut last_iso_rev: u64 = u64::MAX;
            let mut last_iso_poll =
                std::time::Instant::now() - std::time::Duration::from_secs(5);
            let mut microphone: Option<Endpoint> = None;
            let mut encoder: Option<AacEncoder> = None;
            let mut mic_encoder: Option<AacEncoder> = None;
            let mut last_attempt = std::time::Instant::now() - std::time::Duration::from_secs(2);
            let mut current_mic_id = mic_device.read().clone();

            const FRAME_SAMPLES: usize = 1024 * CHANNELS as usize;
            let frame_duration_hns: i64 = (1024 * HNS_PER_SECOND) / SAMPLE_RATE as i64;

            let mut sys_pending: Vec<f32> = Vec::with_capacity(FRAME_SAMPLES * 8);
            let mut mic_pending: Vec<f32> = Vec::with_capacity(FRAME_SAMPLES * 8);
            let mut mic_capture_scratch: Vec<f32> = Vec::with_capacity(FRAME_SAMPLES * 4);
            let mut mic_processor = crate::media::denoise::MicDenoiseProcessor::new();
            let mut mixed_pending: Vec<f32> = Vec::with_capacity(FRAME_SAMPLES * 8);
            let mut pcm = Vec::<i16>::with_capacity(FRAME_SAMPLES);
            let mut qpc_first: Option<i64> = None;
            let mut drift_tick: u32 = 0;

            if !mic {
                mic_denoise.reset_meter();
            }

            let mut next_pts = clock.now_hns();
            let mut mic_next_pts = next_pts;

            while !stop.load(Ordering::Acquire) {
                let requested_mic_id = mic_device.read().clone();
                if requested_mic_id != current_mic_id {
                    current_mic_id = requested_mic_id;
                    if let Some(ep) = microphone.take() {
                        let _ = ep.client.Stop();
                    }
                    mic_processor.reset(&mic_denoise);
                    last_attempt = std::time::Instant::now() - std::time::Duration::from_secs(2);
                }

                let iso_snapshot = isolation.read().clone();
                let iso_active = system && iso_snapshot.enabled && !iso_unsupported;
                let iso_changed = iso_snapshot.revision != last_iso_rev;

                if system && (iso_changed || (iso_active && last_iso_poll.elapsed() >= std::time::Duration::from_secs(2))) {
                    last_iso_rev = iso_snapshot.revision;
                    last_iso_poll = std::time::Instant::now();

                    if !iso_active {
                        iso_use_default_fallback = false;
                        for ep in iso_endpoints.drain(..) {
                            let _ = ep.endpoint.client.Stop();
                        }
                    } else {
                        match resolve_isolation_targets(&iso_snapshot) {
                            None => {
                                // Exclude mode with 0 excluded apps currently running: use normal desktop loopback.
                                iso_use_default_fallback = true;
                                for ep in iso_endpoints.drain(..) {
                                    let _ = ep.endpoint.client.Stop();
                                }
                            }
                            Some(desired) => {
                                iso_use_default_fallback = false;
                                if let Some(ep) = loopback.take() {
                                    let _ = ep.client.Stop();
                                }
                                // Drop endpoints that are no longer desired.
                                iso_endpoints.retain(|ep| {
                                    let keep = desired
                                        .iter()
                                        .any(|&(p, inc)| p == ep.pid && inc == ep.include_tree);
                                    if !keep {
                                        let _ = ep.endpoint.client.Stop();
                                    }
                                    keep
                                });
                                // Open newly-matching endpoints.
                                for (pid, include_tree) in desired {
                                    if iso_endpoints
                                        .iter()
                                        .any(|ep| ep.pid == pid && ep.include_tree == include_tree)
                                    {
                                        continue;
                                    }
                                    match open_process_loopback_endpoint(pid, include_tree) {
                                        Ok(endpoint) => {
                                            iso_endpoints.push(IsolatedEndpoint {
                                                pid,
                                                include_tree,
                                                endpoint,
                                                scratch: Vec::with_capacity(FRAME_SAMPLES),
                                            });
                                        }
                                        Err(e) => {
                                            let code = e.code().0 as u32;
                                            // E_NOTIMPL (0x80004001) on pre-20348 Windows builds.
                                            if code == 0x8000_4001 {
                                                iso_unsupported = true;
                                                *status.lock() = Some(
                                                    "Per-app audio isolation requires Windows 10 21H2 / Windows 11; using standard desktop audio.".into(),
                                                );
                                                for ep in iso_endpoints.drain(..) {
                                                    let _ = ep.endpoint.client.Stop();
                                                }
                                                break;
                                            }
                                            log::debug!(
                                                "[kage::audio] process loopback pid={pid} failed: {e}"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                let need_default_loopback = system && (!iso_active || iso_use_default_fallback);

                if last_attempt.elapsed() >= std::time::Duration::from_secs(1) {
                    last_attempt = std::time::Instant::now();
                    if need_default_loopback && loopback.is_none() {
                        if let Ok(Some(ep)) = open_reported(true, None, &status) {
                            loopback = Some(ep);
                        }
                    }
                    if mic && microphone.is_none() {
                        if let Ok(Some(ep)) = open_reported(false, current_mic_id.as_deref(), &status)
                        {
                            microphone = Some(ep);
                        }
                    }
                    if encoder.is_none()
                        && (loopback.is_some()
                            || !iso_endpoints.is_empty()
                            || iso_active
                            || microphone.is_some())
                    {
                        match AacEncoder::new() {
                            Ok(e) => {
                                encoder = Some(e);
                            }
                            Err(e) => {
                                *status.lock() = Some(format!("AAC encoder unavailable: {e}"));
                                log::warn!("[kage::audio] AAC MFT: {e}");
                            }
                        }
                    }
                    if split_tracks && mic_encoder.is_none() && microphone.is_some() {
                        match AacEncoder::new() {
                            Ok(e) => {
                                mic_encoder = Some(e);
                            }
                            Err(e) => {
                                log::warn!("[kage::audio] secondary mic AAC MFT: {e}");
                            }
                        }
                    }
                    if encoder.is_some()
                        && (!need_default_loopback || loopback.is_some())
                        && (!mic || microphone.is_some())
                        && !iso_unsupported
                    {
                        *status.lock() = None;
                    }
                }

                let has_any_source = loopback.is_some()
                    || !iso_endpoints.is_empty()
                    || iso_active
                    || microphone.is_some();
                if !has_any_source {
                    if microphone.is_none() {
                        mic_processor.reset(&mic_denoise);
                    }
                    next_pts = clock.now_hns();
                    mic_next_pts = next_pts;
                    std::thread::sleep(std::time::Duration::from_millis(poll_ms));
                    continue;
                }

                let sys_start_idx = sys_pending.len();
                if !iso_endpoints.is_empty() {
                    if iso_endpoints.len() == 1 {
                        if !drain_endpoint(
                            &mut iso_endpoints[0].endpoint,
                            &mut sys_pending,
                            &mut qpc_first,
                        ) {
                            let ep = iso_endpoints.remove(0);
                            let _ = ep.endpoint.client.Stop();
                        }
                    } else {
                        let mut dead: Vec<usize> = Vec::new();
                        let mut max_len = 0usize;
                        for (idx, iso_ep) in iso_endpoints.iter_mut().enumerate() {
                            iso_ep.scratch.clear();
                            if !drain_endpoint(
                                &mut iso_ep.endpoint,
                                &mut iso_ep.scratch,
                                &mut qpc_first,
                            ) {
                                dead.push(idx);
                            } else {
                                max_len = max_len.max(iso_ep.scratch.len());
                            }
                        }
                        if max_len > 0 {
                            let start = sys_pending.len();
                            sys_pending.resize(start + max_len, 0.0);
                            for iso_ep in &iso_endpoints {
                                for (i, &s) in iso_ep.scratch.iter().enumerate() {
                                    let dst = &mut sys_pending[start + i];
                                    *dst = (*dst + s).clamp(-1.0, 1.0);
                                }
                            }
                        }
                        for idx in dead.into_iter().rev() {
                            let ep = iso_endpoints.remove(idx);
                            let _ = ep.endpoint.client.Stop();
                        }
                    }
                } else if let Some(ep) = loopback.as_mut() {
                    if !drain_endpoint(ep, &mut sys_pending, &mut qpc_first) {
                        loopback = None;
                    }
                }

                // Prevent double-echo: while Mic Test is playing live mic audio to headphones,
                // silence newly drained system loopback samples so KAGE never records its own
                // headphone monitoring playback into the background Replay Buffer.
                if mic_test_active.load(Ordering::Relaxed) && sys_pending.len() > sys_start_idx {
                    sys_pending[sys_start_idx..].fill(0.0);
                }

                let gg = game_gain.load(Ordering::Acquire) as f32 * 0.001;
                let mg = mic_gain.load(Ordering::Acquire) as f32 * 0.001;
                if gg != 1.0 && sys_pending.len() > sys_start_idx {
                    for s in sys_pending.iter_mut().skip(sys_start_idx) {
                        *s = (*s * gg).clamp(-1.0, 1.0);
                    }
                }

                if let Some(ep) = microphone.as_mut() {
                    mic_capture_scratch.clear();
                    if !drain_endpoint(ep, &mut mic_capture_scratch, &mut qpc_first) {
                        microphone = None;
                        mic_processor.reset(&mic_denoise);
                    } else if !mic_capture_scratch.is_empty() {
                        if mg == 0.0 {
                            mic_processor.reset(&mic_denoise);
                            mic_pending.resize(mic_pending.len() + mic_capture_scratch.len(), 0.0);
                        } else {
                            if mg != 1.0 {
                                for s in &mut mic_capture_scratch {
                                    *s = (*s * mg).clamp(-1.0, 1.0);
                                }
                            }
                            mic_processor.process_stereo(
                                &mic_capture_scratch,
                                &mic_denoise,
                                &mut mic_pending,
                            );
                        }
                    }
                } else {
                    mic_processor.reset(&mic_denoise);
                }

                if split_tracks {
                    // Separate Track 1 (Game/Apps) and Track 2 (Microphone).
                    let now_hns = clock.now_hns();
                    let mut sys_virtual = next_pts
                        + ((sys_pending.len() / FRAME_SAMPLES) as i64) * frame_duration_hns;
                    if now_hns > sys_virtual + frame_duration_hns {
                        if now_hns - sys_virtual > HNS_PER_SECOND * 2 {
                            next_pts = now_hns;
                            sys_pending.clear();
                        } else {
                            while now_hns > sys_virtual + frame_duration_hns
                                && sys_pending.len() < FRAME_SAMPLES * 4
                            {
                                sys_pending.resize(sys_pending.len() + FRAME_SAMPLES, 0.0);
                                sys_virtual += frame_duration_hns;
                            }
                        }
                    }

                    let mut mic_virtual = mic_next_pts
                        + ((mic_pending.len() / FRAME_SAMPLES) as i64) * frame_duration_hns;
                    if now_hns > mic_virtual + frame_duration_hns {
                        if now_hns - mic_virtual > HNS_PER_SECOND * 2 {
                            mic_next_pts = now_hns;
                            mic_pending.clear();
                        } else {
                            while now_hns > mic_virtual + frame_duration_hns
                                && mic_pending.len() < FRAME_SAMPLES * 4
                            {
                                mic_pending.resize(mic_pending.len() + FRAME_SAMPLES, 0.0);
                                mic_virtual += frame_duration_hns;
                            }
                        }
                    }

                    if sys_pending.len() > FRAME_SAMPLES * 32 {
                        sys_pending.drain(..sys_pending.len() - FRAME_SAMPLES * 32);
                    }
                    if mic_pending.len() > FRAME_SAMPLES * 32 {
                        mic_pending.drain(..mic_pending.len() - FRAME_SAMPLES * 32);
                    }

                    if let Some(enc) = encoder.as_mut() {
                        while sys_pending.len() >= FRAME_SAMPLES {
                            pcm.clear();
                            pcm.extend(
                                sys_pending
                                    .drain(..FRAME_SAMPLES)
                                    .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16),
                            );
                            let pts = next_pts;
                            next_pts += frame_duration_hns;
                            drift_tick = drift_tick.wrapping_add(1);
                            if drift_tick % 20 == 0 {
                                let drift_tenths = ((clock.now_hns() - next_pts) / 1_000) as i32;
                                drift_tenths_ms.store(drift_tenths, Ordering::Relaxed);
                            }
                            if !privacy_gate.load(Ordering::Acquire) {
                                emit_encoded_track(
                                    enc,
                                    &pcm,
                                    pts,
                                    TrackKind::Audio,
                                    &ring,
                                    &ring_enabled,
                                    &direct_tx,
                                    &generation,
                                );
                            }
                        }
                    }

                    if let Some(m_enc) = mic_encoder.as_mut() {
                        while mic_pending.len() >= FRAME_SAMPLES {
                            pcm.clear();
                            pcm.extend(
                                mic_pending
                                    .drain(..FRAME_SAMPLES)
                                    .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16),
                            );
                            let pts = mic_next_pts;
                            mic_next_pts += frame_duration_hns;
                            if !privacy_gate.load(Ordering::Acquire) {
                                emit_encoded_track(
                                    m_enc,
                                    &pcm,
                                    pts,
                                    TrackKind::AudioMic,
                                    &ring,
                                    &ring_enabled,
                                    &direct_tx,
                                    &generation,
                                );
                            }
                        }
                    }

                    std::thread::sleep(std::time::Duration::from_millis(poll_ms));
                    continue;
                }

                // Single-track stereo mix path (default, universal player compatibility).
                if system && mic {
                    let sys_live = loopback.is_some() || !iso_endpoints.is_empty();
                    let both_active = sys_live && gg > 0.0 && microphone.is_some() && mg > 0.0;
                    let mix_gain = if both_active { 0.707 } else { 1.0 };

                    let common = sys_pending.len().min(mic_pending.len());
                    for i in 0..common {
                        mixed_pending
                            .push(((sys_pending[i] + mic_pending[i]) * mix_gain).clamp(-1.0, 1.0));
                    }
                    sys_pending.drain(..common);
                    mic_pending.drain(..common);

                    if sys_pending.is_empty() && mic_pending.len() >= FRAME_SAMPLES {
                        let take = (mic_pending.len() / FRAME_SAMPLES) * FRAME_SAMPLES;
                        for s in mic_pending.drain(..take) {
                            mixed_pending.push((s * mix_gain).clamp(-1.0, 1.0));
                        }
                    }
                    if mic_pending.is_empty() && sys_pending.len() >= FRAME_SAMPLES {
                        let take = (sys_pending.len() / FRAME_SAMPLES) * FRAME_SAMPLES;
                        for s in sys_pending.drain(..take) {
                            mixed_pending.push((s * mix_gain).clamp(-1.0, 1.0));
                        }
                    }
                } else if system {
                    mixed_pending.append(&mut sys_pending);
                } else if mic {
                    mixed_pending.append(&mut mic_pending);
                }

                let now_hns = clock.now_hns();
                let mut virtual_pts = next_pts
                    + ((mixed_pending.len() / FRAME_SAMPLES) as i64) * frame_duration_hns;
                if now_hns > virtual_pts + frame_duration_hns {
                    if now_hns - virtual_pts > HNS_PER_SECOND * 2 {
                        next_pts = now_hns;
                        mixed_pending.clear();
                    } else {
                        while now_hns > virtual_pts + frame_duration_hns
                            && mixed_pending.len() < FRAME_SAMPLES * 4
                        {
                            mixed_pending.resize(mixed_pending.len() + FRAME_SAMPLES, 0.0);
                            virtual_pts += frame_duration_hns;
                        }
                    }
                }

                if sys_pending.len() > FRAME_SAMPLES * 16 {
                    sys_pending.drain(..sys_pending.len() - FRAME_SAMPLES * 16);
                }
                if mic_pending.len() > FRAME_SAMPLES * 16 {
                    mic_pending.drain(..mic_pending.len() - FRAME_SAMPLES * 16);
                }
                if mixed_pending.len() > FRAME_SAMPLES * 32 {
                    mixed_pending.drain(..mixed_pending.len() - FRAME_SAMPLES * 32);
                }

                let Some(enc) = encoder.as_mut() else {
                    std::thread::sleep(std::time::Duration::from_millis(poll_ms));
                    continue;
                };

                while mixed_pending.len() >= FRAME_SAMPLES {
                    pcm.clear();
                    pcm.extend(
                        mixed_pending
                            .drain(..FRAME_SAMPLES)
                            .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16),
                    );

                    let pts = next_pts;
                    next_pts += frame_duration_hns;

                    // Update real A/V clock drift every ~20 AAC frames (~426 ms).
                    drift_tick = drift_tick.wrapping_add(1);
                    if drift_tick % 20 == 0 {
                        let drift_tenths = ((clock.now_hns() - next_pts) / 1_000) as i32;
                        drift_tenths_ms.store(drift_tenths, Ordering::Relaxed);
                    }

                    if privacy_gate.load(Ordering::Acquire) {
                        continue;
                    }

                    emit_encoded_track(
                        enc,
                        &pcm,
                        pts,
                        TrackKind::Audio,
                        &ring,
                        &ring_enabled,
                        &direct_tx,
                        &generation,
                    );
                }

                std::thread::sleep(std::time::Duration::from_millis(poll_ms));
            }

            if let Some(ep) = loopback.as_ref() {
                let _ = ep.client.Stop();
            }
            for ep in &iso_endpoints {
                let _ = ep.endpoint.client.Stop();
            }
            if let Some(ep) = microphone.as_ref() {
                let _ = ep.client.Stop();
            }
            mic_processor.reset(&mic_denoise);
            drop(encoder);
            drop(mic_encoder);
        }
    }
}

// macOS ScreenCaptureKit + AVCaptureSession + AudioToolbox AAC implementation

#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
mod imp {
    use super::*;
    use crate::media::denoise::MicDenoiseProcessor;
    use crate::media::macos_ffi::{
        enumerate_audio_devices as mac_enumerate_devices,
        enumerate_audio_sessions as mac_enumerate_sessions, MacAudioCallbacks, MacAudioConfig,
        MacAudioHandle, PcmSource,
    };
    use crate::media::macos_hal::{use_audio_thread_qos, HalMic, HalRender};
    use crate::media::soundboard::monitor_tap::MONITOR_TAP;

    pub(super) fn enumerate_audio_devices() -> Vec<AudioDevice> {
        mac_enumerate_devices()
    }

    pub(super) fn enumerate_audio_sessions() -> Vec<AudioSessionApp> {
        mac_enumerate_sessions()
    }

    fn isolation_mode_byte(mode: AudioIsolationMode) -> u8 {
        match mode {
            AudioIsolationMode::Include => 0,
            AudioIsolationMode::Exclude => 1,
        }
    }

    struct MacAudioSink {
        ring: Arc<Mutex<RollingRingBuffer>>,
        ring_enabled: Arc<AtomicBool>,
        direct_tx: Arc<Mutex<Option<SyncSender<EncodedPacket>>>>,
        generation: Arc<AtomicU32>,
        status: Arc<Mutex<Option<String>>>,
        drift_tenths_ms: Arc<AtomicI32>,
        clock: Arc<QpcClock>,
        privacy_gate: Arc<AtomicBool>,
        last_pts_audio: Mutex<i64>,
        last_pts_mic: Mutex<i64>,
        mic_gain: Arc<AtomicU32>,
        mic_denoise: Arc<MicDenoiseShared>,
        mic_processor: Mutex<MicDenoiseProcessor>,
        mic_test_active: Arc<AtomicBool>,
    }

    impl MacAudioCallbacks for MacAudioSink {
        fn on_packet(&self, track_id: u8, data: &[u8], raw_pts_hns: i64, duration_hns: i64) {
            if data.is_empty() || self.privacy_gate.load(Ordering::Acquire) {
                return;
            }
            let use_ring = self.ring_enabled.load(Ordering::Acquire);
            let direct_sender = self.direct_tx.lock().clone();
            if !use_ring && direct_sender.is_none() {
                return;
            }

            let track = if track_id == 1 {
                TrackKind::AudioMic
            } else {
                TrackKind::Audio
            };
            let last_mutex = match track {
                TrackKind::AudioMic => &self.last_pts_mic,
                _ => &self.last_pts_audio,
            };
            let pts_hns = {
                let mut last = last_mutex.lock();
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
                track,
                data: Arc::from(data),
                pts_hns,
                duration_hns: duration_hns.max(1),
                keyframe: true,
                generation: self.generation.load(Ordering::Acquire),
            };
            if let Some(tx) = direct_sender.as_ref() {
                if use_ring {
                    let _ = tx.try_send(pkt.clone());
                } else {
                    let _ = tx.try_send(pkt);
                    return;
                }
            }
            if use_ring {
                self.ring.lock().push(pkt);
            }
        }

        fn on_pcm(&self, source: PcmSource, samples: &[f32], out: &mut Vec<f32>) {
            match source {
                PcmSource::System => {
                    out.extend_from_slice(samples);
                    // Sounds played during a mic test stay out of clips, as on Windows.
                    if self.mic_test_active.load(Ordering::Relaxed) {
                        out.fill(0.0);
                    } else {
                        MONITOR_TAP.mix_into(out);
                    }
                }
                PcmSource::Mic => {
                    let mut processor = self.mic_processor.lock();
                    let gain = self.mic_gain.load(Ordering::Acquire) as f32 * 0.001;
                    if samples.is_empty() || gain == 0.0 {
                        processor.reset(&self.mic_denoise);
                        out.resize(samples.len(), 0.0);
                        return;
                    }
                    if gain == 1.0 {
                        processor.process_stereo(samples, &self.mic_denoise, out);
                    } else {
                        let scaled: Vec<f32> = samples
                            .iter()
                            .map(|s| (s * gain).clamp(-1.0, 1.0))
                            .collect();
                        processor.process_stereo(&scaled, &self.mic_denoise, out);
                    }
                }
            }
        }

        fn on_error(&self, message: &str) {
            // An empty message means the last problem is over.
            if message.is_empty() {
                *self.status.lock() = None;
                return;
            }
            *self.status.lock() = Some(message.to_string());
            log::warn!("[kage::audio] {message}");
        }

        fn on_drift(&self, drift_tenths_ms: i32) {
            self.drift_tenths_ms
                .store(drift_tenths_ms, Ordering::Relaxed);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_mic_test(
        epoch: Instant,
        active_flag: Arc<AtomicBool>,
        mode_atomic: Arc<AtomicU8>,
        test_gain: Arc<AtomicU32>,
        last_touch_ms: Arc<AtomicU64>,
        test_meter: Arc<MicDenoiseShared>,
        last_error: Arc<Mutex<Option<String>>>,
        mic_device: Arc<parking_lot::RwLock<Option<String>>>,
        stop: Arc<AtomicBool>,
        init_tx: std::sync::mpsc::SyncSender<Result<(), String>>,
    ) {
        const PRIME_FRAMES: usize = 960; // 20 ms
        const MAX_LATENCY_FRAMES: usize = 2880; // 60 ms, same ceiling as Windows

        use_audio_thread_qos();
        let mut mic_id = mic_device.read().clone();
        let opened = HalMic::open(mic_id.as_deref(), None).and_then(|mic| {
            let render = HalRender::open(None, PRIME_FRAMES, MAX_LATENCY_FRAMES)
                .map_err(|e| format!("Speaker/headphone output unavailable: {e}"))?;
            Ok((mic, render))
        });
        let (mut mic, mut render) = match opened {
            Ok(devices) => devices,
            Err(msg) => {
                *last_error.lock() = Some(msg.clone());
                active_flag.store(false, Ordering::Release);
                mode_atomic.store(MicTestMode::Off.to_u8(), Ordering::Release);
                test_meter.reset_meter();
                let _ = init_tx.send(Err(msg));
                return;
            }
        };
        let _ = init_tx.send(Ok(()));

        let mut processor = MicDenoiseProcessor::new();
        let mut blender = crate::media::denoise::MicAbBlender::new(MicTestMode::from_u8(
            mode_atomic.load(Ordering::Acquire),
        ));
        let mut captured: Vec<f32> = Vec::with_capacity(8192);
        let mut processed: Vec<f32> = Vec::with_capacity(8192);
        let mut raw_aligned: Vec<f32> = Vec::with_capacity(8192);
        let mut blended: Vec<f32> = Vec::with_capacity(MAX_LATENCY_FRAMES * 2);

        while !stop.load(Ordering::Acquire) {
            let idle_ms = (epoch.elapsed().as_millis() as u64)
                .saturating_sub(last_touch_ms.load(Ordering::Acquire));
            let mode = MicTestMode::from_u8(mode_atomic.load(Ordering::Acquire));
            if idle_ms >= MIC_TEST_WATCHDOG_MS || mode == MicTestMode::Off {
                break;
            }

            captured.clear();
            let wanted = mic_device.read().clone();
            if wanted != mic_id || !mic.drain(&mut captured) {
                mic_id = wanted;
                processor.reset(&test_meter);
                blender.reset(mode);
                match HalMic::open(mic_id.as_deref(), None) {
                    Ok(m) => mic = m,
                    Err(e) => {
                        *last_error.lock() = Some(e);
                        break;
                    }
                }
                continue;
            }

            if !captured.is_empty() {
                let gain = test_gain.load(Ordering::Acquire) as f32 * 0.001;
                if gain != 1.0 {
                    for s in &mut captured {
                        *s = (*s * gain).clamp(-1.0, 1.0);
                    }
                }
                processed.clear();
                raw_aligned.clear();
                blended.clear();
                processor.process_stereo_with_raw(
                    &captured,
                    &test_meter,
                    &mut processed,
                    &mut raw_aligned,
                );
                blender.blend_into_fifo(
                    &processed,
                    &raw_aligned,
                    mode,
                    &mut blended,
                    MAX_LATENCY_FRAMES * 2,
                );
                render.write(&blended);
            }
            if !render.is_alive() {
                match HalRender::open(None, PRIME_FRAMES, MAX_LATENCY_FRAMES) {
                    Ok(r) => render = r,
                    Err(e) => {
                        *last_error.lock() = Some(format!("Audio output lost: {e}"));
                        break;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        processor.reset(&test_meter);
        active_flag.store(false, Ordering::Release);
        mode_atomic.store(MicTestMode::Off.to_u8(), Ordering::Release);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        system: bool,
        mic: bool,
        separate_tracks: bool,
        game_gain: Arc<AtomicU32>,
        mic_gain: Arc<AtomicU32>,
        mic_device: Arc<parking_lot::RwLock<Option<String>>>,
        mic_denoise: Arc<crate::media::denoise::MicDenoiseShared>,
        isolation: Arc<parking_lot::RwLock<AudioIsolationConfig>>,
        stop: Arc<AtomicBool>,
        ring: Arc<Mutex<RollingRingBuffer>>,
        ring_enabled: Arc<AtomicBool>,
        direct_tx: Arc<Mutex<Option<SyncSender<EncodedPacket>>>>,
        generation: Arc<AtomicU32>,
        status: Arc<Mutex<Option<String>>>,
        drift_tenths_ms: Arc<AtomicI32>,
        clock: Arc<QpcClock>,
        performance_mode: bool,
        privacy_gate: Arc<AtomicBool>,
        mic_test_active: Arc<AtomicBool>,
    ) {
        let qos = if performance_mode {
            libc::qos_class_t::QOS_CLASS_DEFAULT
        } else {
            libc::qos_class_t::QOS_CLASS_USER_INITIATED
        };
        unsafe {
            let _ = libc::pthread_set_qos_class_self_np(qos, 0);
        }

        let mut last_game_gain = game_gain.load(Ordering::Acquire);
        let mut last_mic_device = mic_device.read().clone();
        let initial_iso = isolation.read().clone();
        let mut last_iso_rev = initial_iso.revision;

        let sink = Arc::new(MacAudioSink {
            ring,
            ring_enabled,
            direct_tx,
            generation,
            status: Arc::clone(&status),
            drift_tenths_ms,
            clock,
            privacy_gate,
            last_pts_audio: Mutex::new(-1),
            last_pts_mic: Mutex::new(-1),
            mic_gain,
            mic_denoise: Arc::clone(&mic_denoise),
            mic_processor: Mutex::new(MicDenoiseProcessor::new()),
            mic_test_active,
        });
        if !mic {
            mic_denoise.reset_meter();
        }
        // Mic gain is applied before denoising, in `on_pcm`, so Swift mixes at unity.
        const MIC_UNITY: u32 = 1000;
        // An "only these apps" clip leaves KAGE's own sounds out, as on Windows.
        let wants_monitor = |iso: &AudioIsolationConfig| {
            system && (!iso.enabled || iso.mode == AudioIsolationMode::Exclude)
        };
        MONITOR_TAP.set_recording(wants_monitor(&initial_iso));

        let cfg = MacAudioConfig {
            system,
            mic,
            separate_tracks,
            game_gain: last_game_gain,
            mic_gain: MIC_UNITY,
            mic_device_id: last_mic_device.as_deref(),
            isolation_enabled: initial_iso.enabled,
            isolation_mode: isolation_mode_byte(initial_iso.mode),
            isolation_targets: &initial_iso.targets,
            performance_mode,
        };

        let handle = match MacAudioHandle::start(&cfg, sink) {
            Ok(h) => h,
            Err(msg) => {
                *status.lock() = Some(msg.clone());
                log::warn!("[kage::audio] failed to start macOS audio engine: {msg}");
                MONITOR_TAP.set_recording(false);
                return;
            }
        };

        while !stop.load(Ordering::Acquire) {
            let gg = game_gain.load(Ordering::Acquire);
            if gg != last_game_gain {
                last_game_gain = gg;
                handle.update_gains(gg, MIC_UNITY);
            }

            let cur_mic = mic_device.read().clone();
            if cur_mic != last_mic_device {
                last_mic_device = cur_mic;
                handle.set_mic_device(last_mic_device.as_deref());
            }

            let iso_now = isolation.read().clone();
            if iso_now.revision != last_iso_rev {
                last_iso_rev = iso_now.revision;
                MONITOR_TAP.set_recording(wants_monitor(&iso_now));
                handle.update_isolation(
                    iso_now.enabled,
                    isolation_mode_byte(iso_now.mode),
                    &iso_now.targets,
                );
            }

            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        MONITOR_TAP.set_recording(false);
        drop(handle);
        mic_denoise.reset_meter();
    }
}

// Non-Windows / simulation stub

#[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
mod imp {
    use super::*;

    pub(super) fn enumerate_audio_devices() -> Vec<AudioDevice> {
        vec![
            AudioDevice {
                id: "default".into(),
                name: "Default Microphone (Simulated)".into(),
                is_default: true,
            },
            AudioDevice {
                id: "headset_mic".into(),
                name: "Headset Microphone (Simulated)".into(),
                is_default: false,
            },
        ]
    }

    pub(super) fn enumerate_audio_sessions() -> Vec<AudioSessionApp> {
        vec![
            AudioSessionApp {
                pid: 4120,
                exe: "valorant-win64-shipping.exe".into(),
                display_name: "VALORANT".into(),
                active: true,
                has_audio_session: true,
            },
            AudioSessionApp {
                pid: 5832,
                exe: "discord.exe".into(),
                display_name: "Discord".into(),
                active: true,
                has_audio_session: true,
            },
            AudioSessionApp {
                pid: 7410,
                exe: "spotify.exe".into(),
                display_name: "Spotify".into(),
                active: true,
                has_audio_session: true,
            },
            AudioSessionApp {
                pid: 9012,
                exe: "chrome.exe".into(),
                display_name: "Google Chrome".into(),
                active: false,
                has_audio_session: true,
            },
        ]
    }

    pub(super) fn sim_mic_test_sample(
        sim_tick: u64,
        cfg: MicDenoiseConfig,
        mode: MicTestMode,
        gain_milli: u32,
    ) -> (f32, f32, f32, bool) {
        if gain_milli == 0 {
            return (
                crate::media::denoise::METER_FLOOR_DB,
                crate::media::denoise::METER_FLOOR_DB,
                0.0,
                false,
            );
        }
        // Deterministic 3.6 s cycle (180 ticks @ 20 ms): 100 ticks speaking, 80 ticks noise floor.
        let phase = sim_tick % 180;
        let speaking = phase < 100;
        let ripple = (sim_tick as f32 * 0.25).sin() * 2.5;
        let base_input_db = if speaking {
            -22.0 + ripple
        } else {
            -48.0 + ripple * 0.4
        };
        let gain_scale = (gain_milli as f32 * 0.001).clamp(0.01, 1.0);
        let input_db = (base_input_db + 20.0 * gain_scale.log10())
            .clamp(crate::media::denoise::METER_FLOOR_DB, 0.0);
        let vad_prob = if speaking {
            (0.85 + 0.07 * (sim_tick as f32 * 0.2).cos()).clamp(0.0, 1.0)
        } else {
            0.05
        };
        let gate_open = if !cfg.voice_gate {
            true
        } else if cfg.gate_auto {
            let sens = cfg.gate_sensitivity as f32 * 0.01;
            let vad_open = 0.16 + sens * 0.64;
            let min_db = -62.0 + sens * 14.0;
            vad_prob >= vad_open && input_db >= min_db
        } else {
            input_db >= cfg.gate_threshold_db as f32
        };
        let processed_output_db = if !gate_open {
            crate::media::denoise::METER_FLOOR_DB
        } else if cfg.enabled && !speaking {
            (input_db - (cfg.suppression_strength as f32 * 0.22))
                .max(crate::media::denoise::METER_FLOOR_DB)
        } else {
            input_db
        };
        let output_db = if mode == MicTestMode::Raw {
            input_db
        } else {
            processed_output_db
        };
        (
            input_db,
            output_db,
            if cfg.needs_rnn() { vad_prob } else { 0.0 },
            gate_open,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_mic_test(
        epoch: Instant,
        active_flag: Arc<AtomicBool>,
        mode_atomic: Arc<AtomicU8>,
        test_gain: Arc<AtomicU32>,
        last_touch_ms: Arc<AtomicU64>,
        test_meter: Arc<MicDenoiseShared>,
        _last_error: Arc<Mutex<Option<String>>>,
        _mic_device: Arc<parking_lot::RwLock<Option<String>>>,
        stop: Arc<AtomicBool>,
        init_tx: std::sync::mpsc::SyncSender<Result<(), String>>,
    ) {
        let mut sim_tick: u64 = 0;
        let initial_mode = MicTestMode::from_u8(mode_atomic.load(Ordering::Acquire));
        let cfg = test_meter.load_config();
        let (in_db, out_db, vad, gate_open) = sim_mic_test_sample(
            sim_tick,
            cfg,
            initial_mode,
            test_gain.load(Ordering::Acquire),
        );
        test_meter.update_meter(
            true,
            initial_mode == MicTestMode::Processed && cfg.any_processing_active(),
            in_db,
            out_db,
            vad,
            gate_open,
        );
        sim_tick = sim_tick.wrapping_add(1);
        let _ = init_tx.send(Ok(()));

        while !stop.load(Ordering::Acquire) {
            let now_ms = epoch.elapsed().as_millis() as u64;
            let last_touch = last_touch_ms.load(Ordering::Acquire);
            if now_ms.saturating_sub(last_touch) >= MIC_TEST_WATCHDOG_MS {
                break;
            }
            let mode = MicTestMode::from_u8(mode_atomic.load(Ordering::Acquire));
            if mode == MicTestMode::Off {
                break;
            }
            let cfg = test_meter.load_config();
            let (in_db, out_db, vad, gate_open) =
                sim_mic_test_sample(sim_tick, cfg, mode, test_gain.load(Ordering::Acquire));
            test_meter.update_meter(
                true,
                mode == MicTestMode::Processed && cfg.any_processing_active(),
                in_db,
                out_db,
                vad,
                gate_open,
            );
            sim_tick = sim_tick.wrapping_add(1);
            std::thread::sleep(Duration::from_millis(20));
        }

        active_flag.store(false, Ordering::Release);
        mode_atomic.store(MicTestMode::Off.to_u8(), Ordering::Release);
        test_meter.reset_meter();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        system: bool,
        mic: bool,
        separate_tracks: bool,
        _game_gain: Arc<AtomicU32>,
        mic_gain: Arc<AtomicU32>,
        _mic_device: Arc<parking_lot::RwLock<Option<String>>>,
        mic_denoise: Arc<crate::media::denoise::MicDenoiseShared>,
        _isolation: Arc<parking_lot::RwLock<AudioIsolationConfig>>,
        stop: Arc<AtomicBool>,
        ring: Arc<Mutex<RollingRingBuffer>>,
        ring_enabled: Arc<AtomicBool>,
        direct_tx: Arc<Mutex<Option<SyncSender<EncodedPacket>>>>,
        generation: Arc<AtomicU32>,
        _status: Arc<Mutex<Option<String>>>,
        drift_tenths_ms: Arc<AtomicI32>,
        _clock: Arc<QpcClock>,
        _performance_mode: bool,
        privacy_gate: Arc<AtomicBool>,
        _mic_test_active: Arc<AtomicBool>,
    ) {
        let frame_hns = 1024 * HNS_PER_SECOND / SAMPLE_RATE as i64;
        let mut pts = 0i64;
        let mut sim_tick: u64 = 0;
        let split_tracks = separate_tracks && system && mic;
        drift_tenths_ms.store(12, Ordering::Relaxed); // 1.2 ms nominal simulated drift
        if !mic {
            mic_denoise.reset_meter();
        }
        while !stop.load(Ordering::Acquire) {
            let privacy_blocked = privacy_gate.load(Ordering::Acquire);
            if mic {
                let mg = mic_gain.load(Ordering::Acquire);
                if mg == 0 || privacy_blocked {
                    mic_denoise.reset_meter();
                } else {
                    let cfg = mic_denoise.load_config();
                    // Deterministic 4-second synthetic voice cycle (~190 ticks @ 21 ms):
                    // 120 ticks speaking, 70 ticks quiet room floor.
                    let phase = sim_tick % 190;
                    let speaking = phase < 120;
                    let ripple = ((sim_tick as f32 * 0.25).sin()) * 3.0;
                    let input_db = if speaking {
                        -22.0 + ripple
                    } else {
                        -56.0 + ripple * 0.5
                    };
                    let vad_prob = if speaking {
                        (0.84 + 0.08 * (sim_tick as f32 * 0.2).cos()).clamp(0.0, 1.0)
                    } else {
                        0.06
                    };
                    let denoise_active = cfg.any_processing_active();
                    let gate_open = if !cfg.voice_gate {
                        true
                    } else if cfg.gate_auto {
                        let sens = cfg.gate_sensitivity as f32 * 0.01;
                        let vad_open = 0.16 + sens * 0.64;
                        let min_db = -62.0 + sens * 14.0;
                        vad_prob >= vad_open && input_db >= min_db
                    } else {
                        input_db >= cfg.gate_threshold_db as f32
                    };
                    let output_db = if !gate_open {
                        crate::media::denoise::METER_FLOOR_DB
                    } else if cfg.enabled && !speaking {
                        (input_db - (cfg.suppression_strength as f32 * 0.18))
                            .max(crate::media::denoise::METER_FLOOR_DB)
                    } else {
                        input_db
                    };
                    mic_denoise.update_meter(
                        true,
                        denoise_active,
                        input_db,
                        output_db,
                        if cfg.needs_rnn() { vad_prob } else { 0.0 },
                        gate_open,
                    );
                }
            }
            sim_tick = sim_tick.wrapping_add(1);

            if !privacy_blocked {
                let use_ring = ring_enabled.load(Ordering::Acquire);
                let direct_sender = direct_tx.lock().clone();
                if use_ring || direct_sender.is_some() {
                    let gen = generation.load(Ordering::Acquire);
                    let tracks: &[TrackKind] = if split_tracks {
                        &[TrackKind::Audio, TrackKind::AudioMic]
                    } else {
                        &[TrackKind::Audio]
                    };
                    for &track in tracks {
                        let pkt = EncodedPacket {
                            track,
                            data: Arc::from(vec![0u8; 384].into_boxed_slice()),
                            pts_hns: pts,
                            duration_hns: frame_hns,
                            keyframe: true,
                            generation: gen,
                        };
                        if let Some(tx) = direct_sender.as_ref() {
                            if use_ring {
                                let _ = tx.try_send(pkt.clone());
                            } else {
                                let _ = tx.try_send(pkt);
                                continue;
                            }
                        }
                        if use_ring {
                            ring.lock().push(pkt);
                        }
                    }
                }
            }
            pts += frame_hns;
            std::thread::sleep(std::time::Duration::from_millis(21));
        }
        mic_denoise.reset_meter();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn normalizes_target_exes_and_deduplicates() {
        let out = AudioIsolationConfig::normalized_targets(&[
            "  VALORANT-Win64-Shipping.EXE ".into(),
            "discord".into(),
            "Discord.exe".into(),
            "".into(),
            "  ".into(),
        ]);
        assert_eq!(out, vec!["valorant-win64-shipping.exe", "discord.exe"]);
    }

    #[cfg(not(windows))]
    #[test]
    fn normalizes_targets_without_exe_and_deduplicates() {
        let out = AudioIsolationConfig::normalized_targets(&[
            "  Discord ".into(),
            "discord".into(),
            "Spotify".into(),
            "".into(),
            "  ".into(),
        ]);
        assert_eq!(out, vec!["discord", "spotify"]);
    }

    #[cfg(all(windows, not(feature = "headless-sim")))]
    #[test]
    fn enumerate_sessions_and_process_loopback_smoke() {
        // Must never panic or fail memory hygiene even when no audio apps are playing.
        let sessions = enumerate_audio_sessions();
        println!("Detected {} selectable apps:", sessions.len());
        for s in &sessions {
            println!(
                "  - {} ({}) pid={} active={} audio_session={}",
                s.display_name, s.exe, s.pid, s.active, s.has_audio_session
            );
            assert!(!s.exe.is_empty());
            assert!(!s.display_name.is_empty());
            assert!(s.pid > 0);
        }
        // Verify Process Loopback activation against our own process tree cleans up cleanly.
        unsafe {
            let _com = imp::ComGuard::init();
            if let Ok(ep) = imp::open_process_loopback_endpoint(std::process::id(), true) {
                let _ = ep.client.Stop();
            }
        }
    }

    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    #[test]
    fn resamples_16khz_mono_and_softclips_mix_into_valid_aac() {
        let (mixed_pcm, aac_packets) =
            super::macos_test_resample_mix_aac(16_000, 1, 1.0, 1.0)
                .expect("resampling + soft-clip + AAC encode should succeed");
        assert!(!mixed_pcm.is_empty(), "pre-AAC mixed PCM must be populated");
        assert!(
            mixed_pcm.iter().all(|s| s.is_finite()),
            "all pre-AAC mixed PCM samples must be finite"
        );
        let peak = mixed_pcm
            .iter()
            .copied()
            .map(f32::abs)
            .fold(0.0f32, f32::max);
        assert!(
            peak > 0.7 && peak <= 1.0,
            "soft-clipped peak under loud 1.0 + 1.0 input must stay <= 1.0 (got {peak})"
        );
        assert_eq!(
            aac_packets.len(),
            4,
            "four consecutive 1024-sample AAC packets should be produced"
        );
        assert!(
            aac_packets.iter().all(|pkt| pkt.len() > 2),
            "every encoded AAC packet must have len > 2 bytes"
        );
        assert!(
            aac_packets.iter().skip(1).any(|pkt| pkt.len() > 32),
            "post-priming AAC frames must contain full audio payloads"
        );
    }

    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    #[test]
    fn resamples_44100_stereo_and_encodes_48khz_aac_sequence() {
        let (pcm_441, pkts_441) =
            super::macos_test_resample_mix_aac_frames(44_100, 2, 0.6, 0.6, 8)
                .expect("44.1 kHz stereo resample + AAC sequence should succeed");
        assert_eq!(pcm_441.len(), 8 * 1024 * 2);
        assert!(pcm_441.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        assert_eq!(pkts_441.len(), 8);
        assert!(pkts_441.iter().all(|pkt| pkt.len() > 2));

        let (pcm_48, pkts_48) =
            super::macos_test_resample_mix_aac_frames(48_000, 2, 0.5, 0.0, 10)
                .expect("48 kHz stereo passthrough + AAC sequence should succeed");
        assert_eq!(pcm_48.len(), 10 * 1024 * 2);
        assert_eq!(pkts_48.len(), 10);
        assert!(pkts_48.iter().all(|pkt| pkt.len() > 2));
    }

    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    #[test]
    fn enumerates_macos_audio_input_devices_without_panicking() {
        let devices = super::enumerate_audio_devices();
        for d in &devices {
            assert!(!d.id.is_empty());
            assert!(!d.name.is_empty());
        }
        let sessions = super::enumerate_audio_sessions();
        for s in &sessions {
            assert!(s.pid > 0);
            assert!(!s.exe.is_empty());
            assert!(!s.display_name.is_empty());
        }
    }

    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    #[test]
    fn classifies_audio_routers_without_false_positives() {
        use crate::media::macos_ffi::audio_test_is_known_router;

        for &(bundle_id, exe) in &[
            ("com.vorssaint.utils", "Vorssaint"),
            ("com.rogueamoeba.soundsource", "SoundSource"),
            ("com.bitgapp.eqmac", "eqMac"),
            ("com.bearisdriving.bgm.app", "BGMApp"),
            ("com.finetuneapp.finetune", "FineTune"),
        ] {
            assert!(
                audio_test_is_known_router(bundle_id, exe),
                "expected known audio router to match: {bundle_id} / {exe}"
            );
        }

        for &(bundle_id, exe) in &[
            ("com.hnc.discord", "Discord"),
            ("com.brave.Browser", "Brave Browser"),
            ("com.google.Chrome", "Google Chrome"),
            ("app.kage.studio", "KAGE"),
            ("com.obsproject.obs-studio", "OBS"),
        ] {
            assert!(
                !audio_test_is_known_router(bundle_id, exe),
                "unexpected false positive on non-router app: {bundle_id} / {exe}"
            );
        }
    }

    #[cfg(feature = "headless-sim")]
    #[test]
    fn mic_test_mode_lifecycle_updates_idle_meter_and_resets_cleanly() {
        use crate::media::denoise::{MicDenoiseConfig, MicTestMode, METER_FLOOR_DB};
        use crate::media::recorder::CaptureEngine;

        let engine = CaptureEngine::new();
        assert!(!engine.is_running(), "engine starts Idle");

        let init = engine.mic_meter();
        assert!(!init.active);
        assert!(!init.test_active);
        assert_eq!(init.test_mode, MicTestMode::Off);
        assert!(init.test_error.is_none());

        // Off -> Processed while engine is completely Idle.
        let proc_snap = engine
            .set_mic_test_mode(MicTestMode::Processed, 100)
            .expect("set_mic_test_mode(Processed) should succeed in headless-sim");
        assert!(proc_snap.active);
        assert!(proc_snap.test_active);
        assert_eq!(proc_snap.test_mode, MicTestMode::Processed);
        assert!(proc_snap.denoise_active);
        assert!(proc_snap.test_error.is_none());
        assert!(proc_snap.input_db > METER_FLOOR_DB);

        // Live A/B switch Processed -> Raw without stopping or reopening.
        let raw_snap = engine
            .set_mic_test_mode(MicTestMode::Raw, 100)
            .expect("set_mic_test_mode(Raw) should succeed in headless-sim");
        assert!(raw_snap.active);
        assert!(raw_snap.test_active);
        assert_eq!(raw_snap.test_mode, MicTestMode::Raw);
        assert!(!raw_snap.denoise_active);
        assert!(raw_snap.test_error.is_none());
        assert!((raw_snap.output_db - raw_snap.input_db).abs() < 0.2);

        // Verify simulated noise floor produces higher output_db in Raw than Processed.
        let cfg = MicDenoiseConfig::default();
        let (_, proc_noise_db, _, proc_gate) =
            imp::sim_mic_test_sample(140, cfg, MicTestMode::Processed, 1000);
        let (_, raw_noise_db, _, _) = imp::sim_mic_test_sample(140, cfg, MicTestMode::Raw, 1000);
        assert!(!proc_gate);
        assert!(
            raw_noise_db > proc_noise_db + 15.0,
            "Raw noise floor ({raw_noise_db:.1} dB) must be significantly louder than Processed ({proc_noise_db:.1} dB)"
        );

        // Raw -> Off cleans up thread and resets meter to idle.
        let off_snap = engine
            .set_mic_test_mode(MicTestMode::Off, 100)
            .expect("set_mic_test_mode(Off) should succeed");
        assert!(!off_snap.active);
        assert!(!off_snap.test_active);
        assert_eq!(off_snap.test_mode, MicTestMode::Off);
        assert_eq!(off_snap.input_db, METER_FLOOR_DB);
        assert_eq!(off_snap.output_db, METER_FLOOR_DB);
        assert!(off_snap.test_error.is_none());
    }

    #[cfg(all(windows, not(feature = "headless-sim")))]
    #[test]
    fn windows_mic_test_controller_lifecycle_smoke() {
        use crate::media::denoise::{MicTestMode, METER_FLOOR_DB};
        use crate::media::recorder::CaptureEngine;

        let engine = CaptureEngine::new();
        let snap = engine
            .set_mic_test_mode(MicTestMode::Processed, 100)
            .expect("set_mic_test_mode should not panic on Windows");
        if snap.test_active {
            assert_eq!(snap.test_mode, MicTestMode::Processed);
            let raw = engine
                .set_mic_test_mode(MicTestMode::Raw, 100)
                .expect("live switch to Raw should succeed");
            assert!(raw.test_active);
            assert_eq!(raw.test_mode, MicTestMode::Raw);
        } else {
            // Headless Windows runner without mic/speaker hardware must surface a clean error.
            assert!(snap.test_error.is_some());
            assert_eq!(snap.test_mode, MicTestMode::Off);
        }
        let off = engine
            .set_mic_test_mode(MicTestMode::Off, 100)
            .expect("stop mic test should always succeed");
        assert!(!off.test_active);
        assert_eq!(off.test_mode, MicTestMode::Off);
        assert_eq!(off.input_db, METER_FLOOR_DB);
        assert!(off.test_error.is_none());
    }
}

/// Driven by `scripts/macos-e2e/run.mjs`, which listens to the output while this runs.
#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]
mod mac_live_tests {
    use super::*;

    #[test]
    #[ignore = "needs loopback audio devices; run through scripts/macos-e2e"]
    fn mac_mic_test_live() {
        let mic = std::env::var("KAGE_E2E_MIC").expect("KAGE_E2E_MIC");
        let device = Arc::new(parking_lot::RwLock::new(Some(mic)));
        let controller = MicTestController::new(MicDenoiseConfig::default());
        let stamp = |label: &str| {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs_f64();
            println!("{label} {t:.3}");
        };
        for (label, mode, secs) in [
            ("RAW", MicTestMode::Raw, 6),
            ("PROCESSED", MicTestMode::Processed, 6),
        ] {
            controller.set_mode(mode, 100, Arc::clone(&device)).unwrap();
            stamp(label);
            std::thread::sleep(Duration::from_secs(secs));
            assert_eq!(controller.last_error(), None);
            assert!(controller.is_active());
        }
        controller.stop();
        stamp("OFF");
        assert!(!controller.is_active());
        std::thread::sleep(Duration::from_millis(300));
    }
}
