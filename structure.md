# KAGE Studio Architecture & Debugging Guide

> Active branch: `Mac-OS_Branch` | App ID: `app.kage.studio` | Version: `2.0.5`

## 1. Overview & Tech Stack

**KAGE** is a Tauri v2 (`2.1.1`) desktop instant-replay and direct MP4 capture studio built with a Rust backend (`src-tauri/`) and a React 19 + TypeScript + Tailwind v4 frontend (`src/`).

Core pipeline invariant: keep video frames GPU-resident with zero CPU pixel readback, encode once to H.264/HEVC packets (`EncodedPacket` carrying `Arc<[u8]>` in a 100 ns `HNS_PER_SECOND` timebase), and fan those packets out to either or both sinks:

1. **Instant Replay (`Alt+C`)**: Bounded circular RAM buffer (`RollingRingBuffer`) holding the last `5-600` seconds (default `60` s). Flushing copies keyframe-aligned packets to MP4 without interrupting capture.
2. **Direct MP4 Recording (`Alt+R`)**: Dedicated writer thread (`kage-rec-writer`) draining a bounded `mpsc::sync_channel(256)` straight to disk. Uses `0` ring buffer RAM when the replay buffer is disarmed, or shares the live hardware encoder when already armed.

---

## 2. Runtime Pipeline & Thread Architecture

```text
  [Display Capture] ──(GPU convert/scale + HW H.264/HEVC)──> kage-capture (recorder.rs)
                                                                     │
  [System Audio + Mic] ──(Mix or 2-track 48kHz stereo AAC)──> kage-audio (audio.rs)
                                                                     │
                 Shared QpcClock (100ns HNS) + generation + privacy_gate
                                                                     │
                                    ┌────────────────────────────────┴────────────────────────────────┐
                                    ▼                                                                 ▼
                         RollingRingBuffer                                                 direct_tx (sync_channel 256)
                      (Arc<Mutex<...>>, Alt+C)                                                       │
                                    │                                                                 ▼
                         flush_to_disk() -> mux_packets_to_mp4()                          kage-rec-writer (Alt+R)
                                                                                           run_direct_writer() -> .mp4
```

Background loops driving UI and policy:

- **Backend 1 Hz stats ticker** (`src-tauri/src/lib.rs:149-172`): emits `kage://stats` every `1000` ms only while the `main` window is visible and not minimized.
- **Frontend 5 s foreground poll** (`src/App.tsx:571-674`): calls `get_foreground_game` every `5000` ms when `autoSwitchProfiles`, `privacyPauseWhenUnfocused`, `autosaveOnGameExit`, or the `profiles` tab is active. Applies `PRIVACY_HYSTERESIS_MS` (`10_000` ms) before toggling the engine privacy gate.
- **Frontend 5 s ECO poll** (`src/App.tsx:677-726`): calls `get_power_state` every `5000` ms when `adaptiveEco` is enabled, applying `ECO_HYSTERESIS_MS` (`10_000` ms) via `decideEco` before shrinking or restoring `bufferSeconds`.

---

## 3. File & Module Map

### Backend (`src-tauri/`)

| File | Lines | Responsibility |
| --- | ---: | --- |
| `src-tauri/src/main.rs` | 6 | Binary entry shim (`windows_subsystem = "windows"` in release) calling `kage_lib::run()`. |
| `src-tauri/src/lib.rs` | 458 | Tauri setup, plugins (`single-instance`, `opener`, `dialog`, `notification`, `autostart`, `global-shortcut`), tray menu (`kage-tray`), 1 Hz stats emitter, minimize-to-tray + `trim_working_set()`, 48 IPC commands. |
| `src-tauri/src/commands.rs` | 1691 | `AppState`, all 48 `#[tauri::command]` handlers, path validators (`validate_output_dir`, `validate_clip_path`, `validate_external_source_path`, `validate_accessible_video_path`), `privacy_should_gate()`, `clipboard::copy_files`, atomic `SettingsPatch` hotkey swap/rollback. |
| `src-tauri/src/hotkeys.rs` | 466 | Shortcut parsing/validation/rebind (`Alt+C`, `Alt+R`, `Alt+Shift+C`), background trigger handlers (`trigger_save`, `trigger_record_toggle`, `trigger_toggle`), `publish_saved_clip`. |
| `src-tauri/src/settings.rs` | 362 | `Settings`, `CaptureProfile`, `ProfileMapEntry`, `AudioIsolationMode`, Game Mode caps (`apply_performance_caps`: caps replay to `1080p60` when `performance_mode` is true), atomic JSON persistence. |
| `src-tauri/src/clipmeta.rs` | 320 | `ClipMetaStore` (`clip_meta.json`): per-clip `favorite` and `tags` (max 12 tags, 24 chars each), rename key migration, offline-safe pruning (`merge_into`). |
| `src-tauri/src/foreground.rs` | 142 | Active window executable and title lookup (`get_foreground_game`, `foreground_exe`). Windows uses `GetForegroundWindow` + Toolhelp32 snapshot; non-Windows/sim returns `None`. |
| `src-tauri/src/power.rs` | 66 | Battery and physical RAM snapshot (`read_power_state`) for Adaptive ECO. Non-Windows/sim returns AC + 8 GB free / 16 GB total. |
| `src-tauri/src/media/mod.rs` | 11 | Re-exports `audio`, `library`, `recorder` and core types. |
| `src-tauri/src/media/recorder.rs` | 4849 | `CaptureEngine`, `SharedState`, `RollingRingBuffer`, `QpcClock`, `EncoderVendor`, `VideoFormatHeader`, `enumerate_monitors`, `free_disk_bytes`, `process_rss_bytes`. Platform dispatch at L4117-4120 between `mod win` (L1503-3911: DXGI + D3D11 VideoProcessor + MFT NVENC/AMF/QSV + SinkWriter) and `mod sim` (L3913-4113). |
| `src-tauri/src/media/audio.rs` | 2005 | `AudioCapture`, `AudioDevice`, `AudioSessionApp`, `AudioIsolationConfig`, `enumerate_audio_devices`, `enumerate_audio_sessions`. Dispatches `mod imp`: Windows WASAPI loopback + Process Loopback + mic + AAC MFT (L165-1846) vs stub (L1851-1964). |
| `src-tauri/src/media/library.rs` | 2597 | Directory scanning, `ProbeCache`, disk-backed JPEG thumbnails (`thumbs/`), PNG snapshots, lossless stream-copy trim/split, size-targeted export (`exports/`). Dispatches `mod imp`: Windows MF (L579-2015) vs stub (L2018-2085). |
| `src-tauri/build.rs` | 13 | Runs `tauri_build::build()` and delay-loads `mf.dll`, `mfplat.dll`, `mfreadwrite.dll` on Windows. |
| `src-tauri/Cargo.toml` | 106 | Crate config (`kage_lib`), `headless-sim` feature, `windows` 0.58.0 gated under `[target.'cfg(windows)'.dependencies]`. |
| `src-tauri/tauri.conf.json` | 63 | Window config (`1280x820`, `decorations: false`), CSP, `assetProtocol.scope`, Windows bundle targets (`nsis`, `msi`). |
| `src-tauri/capabilities/default.json` | 25 | Tauri capability permissions for `main` window (window controls, global-shortcut, opener, dialog, notification). |

### Frontend (`src/`)

| File | Lines | Responsibility |
| --- | ---: | --- |
| `src/App.tsx` | 1159 | Root state, Tauri event listeners, 5 s foreground/ECO polling, privacy hysteresis, browser keyboard shortcut shim, toast queue. |
| `src/lib/bridge.ts` | 844 | Typed `kage` IPC wrapper over `window.__TAURI__`; falls back lazily to `src/lib/simEngine.ts` (759 lines) in browser preview. |
| `src/lib/types.ts` | 213 | TypeScript types mirroring Rust IPC payloads (`EngineStats`, `ClipMetadata`, `AppSettings`, `EncoderVendor`, etc.). |
| `src/lib/privacyGate.ts` | 88 | `PrivacyGateHysteresis` and `shouldGateForForeground()` (tested in `privacyGate.test.ts`). |
| `src/lib/powerPolicy.ts` | 95 | `decideEco` and `EcoHysteresis` (tested in `powerPolicy.test.ts`). |
| `src/lib/galleryState.ts` | 96 | Persistent sort/filter/tag view state (tested in `galleryState.test.ts`). |
| `src/lib/selection.ts` | 98 | Multi-select reducer for clip library (tested in `selection.test.ts`). |
| `src/lib/format.ts` | 84 | Duration, byte, and timestamp formatting (tested in `format.test.ts`). |
| `src/lib/thumbCache.ts` | 29 | Bounded in-memory thumbnail cache (`120` entries) fronting disk-cached thumbnails. |
| `src/lib/gpu.ts` | 19 | `isIntegratedAdapter()` heuristic mirroring Rust `is_integrated_gpu()`. |
| `src/lib/sound.ts` | 50 | WebAudio synthesized save chime (`playSaveSound()`). |
| `src/hooks/useVirtualGrid.ts` | - | Virtualized grid windowing hook (tested in `useVirtualGrid.test.ts`). |
| `src/views/*.tsx` | - | `StudioView.tsx` (428), `LibraryView.tsx` (448), `ProfilesView.tsx` (439), `TelemetryView.tsx` (321), `SettingsView.tsx` (869). |
| `src/components/*.tsx` | - | `TitleBar.tsx` (120), `Sidebar.tsx` (162), `TransportBar.tsx` (122), `GalleryGrid.tsx` (495), `ClipTrimmerModal.tsx` (991), `ErrorBoundary.tsx` (63), `Icons.tsx` (289). |

---

## 4. IPC Surface & Event Channels

### Backend -> Frontend Events (`src-tauri/src/commands.rs:50-56`, `src/lib/bridge.ts:105-113`)

- `kage://clip-saved` (`ClipSavedPayload`: clip metadata, `flushMs`, `triggeredBy`, `openTrimmer`)
- `kage://stats` (`EngineStats` at 1 Hz while deck is visible)
- `kage://error` (`string`)
- `kage://hotkey` (`string` combo label)
- `kage://buffer-state` (`EngineStats`)
- `kage://recording-state` (`EngineStats`)
- `kage://deck-hidden` (`()`)

### Tauri `invoke` Commands (48 handlers in `src-tauri/src/lib.rs:197-246`)

- **Capture & Recording**: `start_replay_buffer`, `stop_replay_buffer`, `start_recording`, `stop_recording`, `toggle_recording`, `get_engine_stats`, `get_disk_free_bytes`, `set_buffer_seconds`, `save_instant_replay`, `set_privacy_gate`
- **Library, Trimmer & Export**: `get_recorded_clips`, `open_external_video`, `get_clip_thumbnail`, `trim_clip`, `split_clip`, `delete_clip`, `delete_clips`, `delete_all_clips`, `copy_clips_to_clipboard`, `copy_clip_to_clipboard`, `set_clips_favorite`, `add_clips_tag`, `remove_clips_tag`, `set_clip_favorite`, `set_clip_tags`, `rename_clip`, `extract_png_frame`, `save_png_snapshot`, `export_clip_for_size`, `cleanup_old_clips`, `reveal_clip_in_folder`, `open_output_folder`, `open_clip_external`
- **Settings, Profiles & Devices**: `get_settings`, `update_settings`, `get_monitors`, `get_audio_input_devices`, `get_audio_sessions`, `get_foreground_game`, `get_profiles`, `save_profile`, `delete_profile`, `set_profile_map`, `apply_profile`
- **Window, Power & Debug**: `get_power_state`, `hide_main_window`, `quit_app`, `simulate_device_loss`

---

## 5. Local Storage & Config Paths (Critical macOS Gap)

Currently only Windows resolves persistent directories; non-Windows builds fall back to `std::env::temp_dir().join("KAGE")`, which macOS clears or isolates across reboots.

| Artifact | Windows Path | Current Non-Windows Fallback | Target macOS Path | Source Location |
| --- | --- | --- | --- | --- |
| `settings.json` | `%APPDATA%\KAGE\settings.json` | `$TMPDIR/KAGE/settings.json` | `~/Library/Application Support/KAGE/settings.json` | `src-tauri/src/settings.rs:274-282` |
| `clip_meta.json` | `%APPDATA%\KAGE\clip_meta.json` | `$TMPDIR/KAGE/clip_meta.json` | `~/Library/Application Support/KAGE/clip_meta.json` | `src-tauri/src/clipmeta.rs:203-211` |
| Thumbnail cache | `%APPDATA%\KAGE\thumbs\` | `$TMPDIR/KAGE/thumbs/` | `~/Library/Caches/KAGE/thumbs/` (or App Support) | `src-tauri/src/media/library.rs:370-378` |
| Fit-to-size exports | `%APPDATA%\KAGE\exports\` | `$TMPDIR/KAGE/exports/` | `~/Library/Caches/KAGE/exports/` (or App Support) | `src-tauri/src/media/library.rs:380-388` |
| Default clips dir | `%USERPROFILE%\Videos\KAGE` | `$TMPDIR/KAGE` | `~/Movies/KAGE` | `src-tauri/src/media/recorder.rs:762-770` |
| Frontend fallback | `C:\Users\You\Videos\KAGE` | same Windows string | OS-aware preview default | `src/lib/bridge.ts:123` |
| Asset protocol scope | `$VIDEO/KAGE/**`, `$HOME/Videos/KAGE/**`, `$APPDATA/KAGE/thumbs/**` | missing `$HOME/Movies/KAGE/**` | Add `$MOVIE/KAGE/**`, `$HOME/Movies/KAGE/**`, `$APPCONFIG/thumbs/**` | `src-tauri/tauri.conf.json:37` |

---

## 6. Platform Seam Map: Windows -> macOS (Zero-BlackHole Native Audio)

KAGE isolates OS code behind `#[cfg(all(windows, not(feature = "headless-sim")))]` vs `#[cfg(any(not(windows), feature = "headless-sim"))]`. Introducing `#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]` preserves the UI, `RollingRingBuffer`, `AppState`, and IPC contracts intact.

| Subsystem | Current Windows Seam | Native macOS Replacement (No BlackHole) |
| --- | --- | --- |
| Screen + internal audio capture | `mod win` in `recorder.rs` (DXGI Desktop Duplication) + `mod imp` in `audio.rs` (WASAPI loopback + Process Loopback) | `ScreenCaptureKit` (`SCStream` captures display frames + system audio + per-app audio include/exclude natively via `SCContentFilter` without virtual audio drivers like BlackHole; optional CoreAudio Process Tap `CATapDescription` on macOS 14.2+ for audio-only isolation). |
| Microphone capture | `audio.rs` WASAPI capture endpoint + `CoCreateInstance` | `AVCaptureDevice` / `AVCaptureAudioDataOutput` or `AVAudioEngine` input node; device list via `AVCaptureDevice::DiscoverySession`. |
| Hardware video encode | `recorder.rs` `IMFTransform` (NVENC / AMF / QSV) | `VideoToolbox` (`VTCompressionSession`) hardware H.264 / HEVC encoding (`EncoderVendor::AppleVideoToolbox` to add in Rust + `src/lib/types.ts`). |
| Audio AAC encode | `audio.rs` Media Foundation AAC MFT | `AudioToolbox` (`AudioConverter`) encoding mixed/split 48 kHz stereo PCM into AAC packets matching `EncodedPacket`. |
| MP4 mux, direct writer, probe, trim, thumbnails, fit-export | `recorder.rs` `IMFSinkWriter` + `library.rs` MF SourceReader/SinkWriter | `AVFoundation` (`AVAssetWriter`, `AVAssetReader`, `AVAssetImageGenerator`, `AVAssetExportSession` / passthrough trim). |
| Clock & monotonic timestamps | `QpcClock` (`QueryPerformanceCounter`) | `mach_absolute_time()` / `clock_gettime_nsec_np(CLOCK_UPTIME_RAW)` mapped to `HNS_PER_SECOND` (`10_000_000`) and synced to `CMSampleBuffer` PTS. |
| Monitor enumeration | `enumerate_monitors()` in `recorder.rs:4162` (DXGI) | `CGGetActiveDisplayList` / `SCShareableContent` display list. |
| Foreground app & privacy gate | `foreground.rs` (`GetForegroundWindow` + Toolhelp32) + `kage`/`explorer` check | `NSWorkspace.shared.frontmostApplication` (bundle ID / executable name) + gate on `KAGE` and `Finder` (`commands.rs:421`, `hotkeys.rs`, `privacyGate.ts`). |
| Power, RAM & disk telemetry | `power.rs` (`GetSystemPowerStatus`, `GlobalMemoryStatusEx`), `recorder.rs` (`GetProcessMemoryInfo`, `GetDiskFreeSpaceExW`) | `IOPSCopyPowerSourcesInfo`, `host_statistics64` / `sysctl` (`hw.memsize`), `proc_pid_rusage` (`rss_bytes`), `statvfs` (`free_disk_bytes`). |
| File clipboard copy | `commands.rs:1510` (`CF_HDROP` via Win32 clipboard) | `NSPasteboard` `writeObjects` with `NSURL` file URLs. |
| Shortcuts & `.exe` assumptions | `Alt+C` / `Alt+R` / `Alt+Shift+C`, `.exe` suffix normalization in `audio.rs:57`, `SettingsView.tsx:190`, `hotkeys.rs:40` | Support macOS-friendly defaults/labels (`Option`/`Cmd`), accept `.app` / bundle IDs / process names without forcing `.exe`. |
| Window chrome, permissions & bundle | `tauri.conf.json` (`decorations: false`, `nsis`/`msi`), `build.rs` delay-load | `Info.plist` (`NSScreenCaptureUsageDescription`, `NSMicrophoneUsageDescription`, `NSAudioCaptureUsageDescription`), macOS TCC permission checks/prompts, `dmg`/`app` bundle targets, macOS titlebar/traffic-light ergonomics. |

---

## 7. Debugging Quick-Lookup (Symptom -> Exact Location)

| Symptom | Where to Look First |
| --- | --- |
| Engine sticks in `starting` or fails within 2 s | `CaptureEngine::start_with_mode_locked` (`src-tauri/src/media/recorder.rs:1075-1093`) waits up to 2000 ms for `EngineState::Buffering` and `video_format` (`VideoFormatHeader`). Check `capture_thread_main` init errors and `shared.fail(...)`. |
| Replay saves `0` frames or errors `EmptyBuffer` | `RollingRingBuffer` (`recorder.rs:353-584`) requires at least one keyframe in the requested window and matching `generation`. Also check `privacy_gate` (`set_privacy_gate(true)` clears the ring at `recorder.rs:1338`). |
| Favorites or tags disappear on macOS/Linux after library scan | **Existing cross-platform bug**: `ClipMetaStore::merge_into` (`src-tauri/src/clipmeta.rs:176-188`) normalizes paths using `\` and appends `\` to `norm_root` (`format!("{norm_root}\\")`), which can fail to match POSIX `/` paths cleanly or prune entries inconsistently. |
| Video preview or thumbnail blank in WebView | Check `assetProtocol.scope` in `src-tauri/tauri.conf.json:37` and `allow_asset_dir` (`src-tauri/src/lib.rs:261-269`) or `open_external_video` (`commands.rs:567`). |
| Privacy mode pauses/resumes late or ignores quick switches | `PRIVACY_HYSTERESIS_MS = 10_000` in `src/App.tsx:85` combined with the `5000` ms poll at `src/App.tsx:669` (`src/lib/privacyGate.ts`). Note: doc comments in `foreground.rs:4` and `privacyGate.ts:4` say 2 s, actual interval is 5 s. |
| Global shortcut fails to bind or conflicts | `hotkeys::validate` and `hotkeys::register_all` (`src-tauri/src/hotkeys.rs:21-108`), plus atomic swap/rollback in `commands::update_settings` (`src-tauri/src/commands.rs:1154-1205`). |
| Memory usage grows high while idle or buffering | `ring_cap_mb` (`src-tauri/src/media/recorder.rs:669-672`) caps ring RAM between `24` MB and `1536` MB (`1.6x` nominal bitrate * buffer seconds). Check `trim_working_set()` in `src-tauri/src/lib.rs:272-286` (currently Windows-only no-op on macOS). |
| Settings changes fail with folder error on macOS | `validate_output_dir` (`src-tauri/src/commands.rs:250-267`) and `validate_external_source_path` (`commands.rs:327-357`) check `c:\windows` etc.; verify `std::fs::canonicalize` behavior and non-Windows path checks. |

---

## 8. Build, Test & Local Machine Readiness

### Standard Verification Commands

```sh
# Frontend typecheck, Vitest suite, and Vite production build
npm run typecheck
npm test
npm run build

# Rust tests (headless simulator works off-Windows) & Clippy
cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
```

### Observed Local Environment (`2026-11-29`)

- **Host OS**: macOS `26.5.1` (`arm64`, build `25F80`)
- **Available tools**: Xcode Command Line Tools (`MacOSX.sdk` `26.5`), `swiftc`, `clang`, `node`, `npm`, `ffmpeg` (`/opt/homebrew/bin/ffmpeg`)
- **Missing prerequisite**: `rustc` and `cargo` are not installed on this machine yet (install via `rustup` before building `src-tauri`).
