# KAGE macOS Native Support Design

> Target branch: `Mac-OS_Branch` | Base version: `2.0.5` | Bundle ID: `app.kage.studio`

## 1. Intent & Why

KAGE is a low-memory, zero-telemetry Instant Replay (`Alt+C` / `Option+C`) and Direct MP4 capture (`Alt+R` / `Option+R`) studio built on Tauri v2, Rust, and React 19. Right now its native capture, audio, library, and system telemetry modules only target Windows (`DXGI`, `WASAPI`, `Media Foundation`), while non-Windows builds fall back to a synthetic simulator (`mod sim`).

Mac users trying to clip gameplay or desktop moments currently hit two recurring friction points:
1. Existing recorders fail to capture internal system/app audio cleanly unless the user installs a virtual audio driver like BlackHole and manually rewires macOS Audio MIDI Setup.
2. Many recorders force an either/or choice between internal audio and microphone input instead of capturing both cleanly from one interface.

Goal: Ship native macOS support inside a single self-contained KAGE `.app` so Mac users can capture display video alongside internal app/system audio only, microphone only, or both simultaneously straight from KAGE's GUI with zero BlackHole setup, synchronized A/V timestamps, and low RAM overhead.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- **Native Zero-Copy Capture & Hardware Encode**: Capture screen frames via `ScreenCaptureKit` (`SCStream`) and encode H.264/HEVC in hardware via `VideoToolbox` (`VTCompressionSession`) directly into KAGE's existing Rust `RollingRingBuffer` (Instant Replay) and `DirectSession` (Direct MP4 recording with `0` ring buffer RAM when replay buffer is disarmed).
- **Zero-BlackHole Dual Audio**: Capture internal macOS system/app audio natively via `ScreenCaptureKit` (`excludesCurrentProcessAudio = true`) and microphone input via `AVCaptureSession`, allowing users to toggle either or both freely in the GUI with independent `0-100%` sliders (`gameVolume`, `micVolume`), device selection (`micDeviceId`), and single-mix or dual-track (`separateAudioTracks`) MP4 output.
- **Synchronized A/V Timeline**: Map video, internal audio, and mic sample timestamps onto one shared monotonic clock aligned to `HNS_PER_SECOND` (`10_000_000` ticks/s) and expose live drift in `EngineStats::audio_drift_ms`.
- **Native MP4 Mux, Library, Trimmer & Export**: Implement `flush_to_disk`, `run_direct_writer`, `probe`, disk-cached 360 px JPEG thumbnails, full-resolution PNG frame extraction, lossless keyframe stream-copy trim/split, and size-targeted export using `AVFoundation`.
- **macOS Persistence & Asset Scope**: Store `settings.json` and `clip_meta.json` under `~/Library/Application Support/KAGE/`, caches (`thumbs/`, `exports/`) under `~/Library/Caches/KAGE/`, default clips under `~/Movies/KAGE/`, update `tauri.conf.json` `assetProtocol.scope`, and fix the POSIX path-separator bug in `src-tauri/src/clipmeta.rs` (`merge_into`).
- **Guided TCC Permissions**: Detect Screen Recording and Microphone authorization status and guide users cleanly to macOS System Settings when permission is missing.
- **Native OS Parity**: Support display enumeration, `NSPasteboard` file copy, `NSWorkspace` foreground detection and `Finder`/`KAGE` privacy gate, per-app audio isolation via `ScreenCaptureKit` `SCContentFilter` (without forcing `.exe` suffixes on macOS), `IOKit`/`mach`/`proc_pid_rusage`/`statvfs` power/RAM/disk telemetry, and `.app`/`.dmg` packaging.

### Non-Goals
- No BlackHole bundling, no custom CoreAudio HAL `AudioServerPlugIn` virtual audio driver.
- No Mac App Store sandboxing, Developer ID signing, Hardened Runtime, or Apple notarization in this phase (user-confirmed: target local ad-hoc `.app` / `.dmg` packaging for testing first; signed/notarized distribution can be added in a later release step).
- No support for macOS 12 Monterey or older.
- No React UI layout redesign, no cloud uploads, no telemetry sockets, and no shelling out to external runtime binaries such as `ffmpeg`.

### Anti-Goals
- Requiring virtual audio devices or external Audio MIDI Setup steps for internal audio.
- Forcing an exclusive choice between internal audio and microphone.
- Noticeable A/V or game-vs-mic drift (>30 ms over a 5-minute clip), distorted/clipping mix when both sources are loud, or KAGE's own save chime leaking into captured audio.
- CPU software encoding when `VideoToolbox` hardware encoding is available, or unbounded frame/PCM memory growth in the capture loop.
- Silent capture failures when macOS TCC Screen Recording or Microphone permissions are denied.
- Any regression to Windows builds, Windows unit tests, or `--features headless-sim` tests.

---

## 3. Constraints

- **Minimum OS (`our call`)**: macOS 13.0 Ventura (`ScreenCaptureKit` audio capture was introduced in macOS 13.0). Primary hardware target is Apple Silicon (`arm64`), while keeping API choices compatible with Intel Macs running macOS 13+.
- **Self-Contained Binary**: All capture, encoding, muxing, probing, thumbnailing, trimming, and exporting must link against Apple system frameworks with zero external runtime CLI dependencies.
- **Local Toolchain Prerequisite**: Host machine (`macOS 26.5.1 arm64`) currently has Xcode Command Line Tools (`MacOSX.sdk 26.5`), `swiftc`, `clang`, `node`, and `npm`, but `rustc` and `cargo` are not yet installed and must be installed via `rustup` before compiling `src-tauri`.
- **Platform Compilation Boundaries**:
  - Windows remains isolated under `#[cfg(all(windows, not(feature = "headless-sim")))]`.
  - macOS lives under `#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]`.
  - `headless-sim` and other non-Windows/non-macOS targets continue to compile with `mod sim` / stubs.
- **Design & Copy Constraints**: Follow `DESIGN.md` (warm obsidian palette, zero em dashes anywhere in UI/Rust strings, real telemetry only, honest empty/error states, no infinite CSS pulse animations).

---

## 4. Decided Architecture & Subsystem Contracts

### 4.1 Language, Build & FFI Boundary (`our call`, confirmed by user)
- Implement native Apple framework calls in a thin Swift static library under `src-tauri/macos/` rather than raw `objc2` bindings across `ScreenCaptureKit` / `VideoToolbox` / `AVFoundation`.
- `src-tauri/build.rs` compiles `src-tauri/macos/*.swift` on macOS targets (skipped when `CARGO_FEATURE_HEADLESS_SIM` is set or target OS is not macOS) via `swiftc -emit-library -static` and emits `cargo:rustc-link-lib` / `cargo:rustc-link-framework` flags for `ScreenCaptureKit`, `VideoToolbox`, `AudioToolbox`, `AVFoundation`, `CoreMedia`, `CoreVideo`, `CoreAudio`, `CoreGraphics`, `AppKit`, `IOKit`, and `Foundation`, plus Swift runtime search paths.
- Rust owns all cross-platform engine state and Tauri integration: `CaptureEngine`, `SharedState`, `RollingRingBuffer`, `QpcClock`, `Settings`, `ClipMetaStore`, `AppState`, `hotkeys.rs`, and all 48 IPC commands.
- Swift exposes `@_cdecl` C-ABI functions consumed by a Rust FFI module (`src-tauri/src/media/macos_ffi.rs`), pushing encoded packets and status callbacks into Rust without holding UI locks.

### 4.2 Video Capture & Hardware Encoding (`recorder.rs`)
- **Capture & Retina Scaling (`our call`)**: `SCStream` + `SCStreamOutput` configured for the target `CGDirectDisplayID` (from `monitor_index`), outputting GPU-backed `CVPixelBuffer` (`kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange`, NV12). `MonitorInfo` reports physical backing pixel dimensions (`CGDisplayCopyDisplayMode` `pixelWidth` / `pixelHeight`), and `SCStreamConfiguration` captures physical backing pixels when `performance_mode` is `false` (`max_height = 0`), while `performance_mode: true` downscales to at most `1080p60` via `compute_canvas_dimensions` to keep RAM and GPU load low on Retina displays.
- **Encode**: `VTCompressionSession` configured for hardware H.264 (`kCMVideoCodecType_H264`) or HEVC (`kCMVideoCodecType_HEVC`) with real-time encoding enabled and B-frames disabled for deterministic low-latency ring packets and clean stream-copy trimming.
- **Encoder Metadata**: Add `EncoderVendor::AppleVideoToolbox` in `src-tauri/src/media/recorder.rs` and mirror `"apple-videotoolbox": "Apple VideoToolbox"` in `src/lib/types.ts` (`VENDOR_LABEL`).
- **Keyframe & Privacy Controls**:
  - Checking `shared.force_key_record.swap(false, Ordering::AcqRel)` triggers `kVTEncodeFrameOptionKey_ForceKeyFrame` on the next frame so `Alt+R` / `Option+R` direct recordings begin on an immediate IDR keyframe.
  - When `shared.privacy_gate` is true, pause submitting frames/audio to the ring and encoder while keeping the stream session lightweight or resetting frame cadence cleanly on resume.
- **Format Header**: Extract SPS/PPS (H.264) or VPS/SPS/PPS (HEVC) parameter sets into `VideoFormatHeader::sequence_header` before transitioning `EngineState` from `Starting` to `Buffering`.

### 4.3 Dual Audio Capture, Mixing & AAC Encoding (`audio.rs`)
- **Internal System / App Audio (Zero BlackHole)**:
  - Enabled on `SCStreamConfiguration` whenever `capture_system_audio` is true: `capturesAudio = true`, `sampleRate = 48000`, `channelCount = 2`, `excludesCurrentProcessAudio = true` (prevents KAGE's save sound or UI audio from entering clips).
- **Microphone Capture (`our call`: `AVCaptureSession` over `SCStream` mic)**:
  - Use `AVCaptureSession` + `AVCaptureAudioDataOutput` for microphone input rather than `SCStreamConfiguration.captureMicrophone`, because `SCStream` microphone capture requires macOS 15.0+ while `AVCaptureSession` works uniformly on macOS 13.0+.
  - Honor `mic_device_id` (`AVCaptureDevice.uniqueID`) when set, falling back to system default audio input device.
  - Resample/convert mic PCM to `48 kHz` stereo float32 (`AudioConverter`) when the selected microphone uses another native rate (such as 44.1 kHz or Bluetooth HFP 16 kHz).
  - **Bluetooth Headset Behavior (`our call`)**: Document in UI hint that macOS switches Bluetooth headsets to low-bandwidth HFP profile when their built-in mic is opened; default to system default mic and let users pick MacBook built-in or USB mic in Settings while keeping internal stereo audio intact.
- **Clock Alignment, Mixing & AAC Output**:
  - `QpcClock` on macOS uses `clock_gettime_nsec_np(CLOCK_UPTIME_RAW)` mapped to `HNS_PER_SECOND` (`10_000_000`), matching `CMSampleBufferGetPresentationTimeStamp` timebase so video, internal audio, and mic share one monotonic timeline.
  - Report smoothed audio-vs-clock drift into `SharedState::audio_drift_tenths_ms`.
  - Apply live atomic `game_gain` and `mic_gain` (`0..1000`, scaled `0-100%`) and soft-clipping (`tanh` or clamped limiter) when mixing `system + mic` into `TrackKind::Audio`.
  - When `separate_audio_tracks` is true and both `system` and `mic` are active, encode two separate `48 kHz` stereo `192 kbps` AAC-LC streams via `AudioToolbox` (`AudioConverter`): `TrackKind::Audio` (internal) and `TrackKind::AudioMic` (microphone).
- **Per-App Audio Isolation (`AudioIsolationConfig`, `our call`)**:
  - Excluded/non-target apps MUST stay visible in the recorded video (`Include` mode isolates audio without blacking out other windows on screen, and `Exclude` mode mutes an app without hiding its window/overlay).
  - Keep the primary video `SCStream` visually unfiltered (`SCContentFilter` captures the full display). When `audio_app_isolation` is enabled:
    - On macOS 14.2+ (Sonoma and newer): capture isolated system audio via CoreAudio Process Tap (`AudioHardwareCreateProcessTap` / `CATapDescription`) matching `audio_app_targets` by PID/process list and mute primary `SCStream` audio, applying live updates whenever `AudioIsolationConfig::revision` changes.
    - On macOS 13.0 to 14.1: disable audio on the primary video `SCStream` and run an auxiliary minimal-canvas, 1 fps audio-only `SCStream` whose `SCContentFilter` (`excludingApplications`) filters only the audio stream.
  - Implement `enumerate_audio_sessions()` via `SCShareableContent` running apps (filtering out background daemons without windows or non-audio helpers) using lowercased `executableURL.lastPathComponent` (falling back to `localizedName`) as `exe` without `.exe` suffixes, and `localizedName` as `displayName`.
  - Note: Keep `.exe` suffix normalization gated to `#[cfg(windows)]` in `AudioIsolationConfig::normalized_targets` (`src-tauri/src/media/audio.rs`) and conditional on OS in `src/views/SettingsView.tsx`.

### 4.4 Muxing, Direct Streaming & Library Operations (`recorder.rs` & `library.rs`)
- **Replay Flush & Direct Writer**: Implement both `mux_packets_to_mp4` and `run_direct_writer` using `AVAssetWriter` (`AVFileType.mp4`) with passthrough `AVAssetWriterInput` (`outputSettings: nil`, `CMVideoFormatDescription` + `CMAudioFormatDescription` constructed from `VideoFormatHeader` and AAC ASBD). Support 1 or 2 audio tracks (`TrackKind::Audio` and optional `TrackKind::AudioMic`) cleanly, and ensure `shouldOptimizeForNetworkUse = false` for fast local writes.
- **Probe (`library.rs`)**: `AVURLAsset` inspection returning duration, dimensions, nominal frame rate, and `has_audio` into `ProbeCache`.
- **Thumbnails & PNG Snapshots**: `AVAssetImageGenerator` (`requestedTimeToleranceBefore/After = .zero` for accurate playhead snapshots, scaled <=360 px JPEG for gallery cache and full-res PNG for `extract_frame_png`).
- **Lossless Trim & Split (`trim_stream_copy`)**: `AVAssetReader` + `AVAssetWriter` passthrough (`outputSettings: nil`) snapping `start` to the nearest preceding keyframe, copying compressed video and audio `CMSampleBuffer`s directly with zero video re-encode, returning actual `snapped_start_seconds`.
- **Fit-to-Size Export (`export_fit_to_size`)**: Honor `compute_fit_to_size_plan` target bitrate and dimensions using hardware `VideoToolbox` / `AVAssetWriter` transcode into `~/Library/Caches/KAGE/exports/`.

### 4.5 TCC Permissions & Graceful Degradation (`our call`)
- Expose 3 macOS permission commands (returning granted/all-true on Windows/sim so frontend code stays cross-platform):
  - `get_macos_permissions()` -> `{ screenRecording: "granted" | "denied" | "not-determined", microphone: "granted" | "denied" | "not-determined" }` using `CGPreflightScreenCaptureAccess()` and `AVCaptureDevice.authorizationStatus(for: .audio)`.
  - `request_macos_permission(kind: "screen" | "microphone")` -> calls `CGRequestScreenCaptureAccess()` or `AVCaptureDevice.requestAccess(for: .audio)`.
  - `open_macos_privacy_settings(kind: "screen" | "microphone")` -> opens `x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture` or `Privacy_Microphone`.
- **Graceful Mic Fallback & First-Launch Autostart (`our call`)**:
  - On macOS startup (`src-tauri/src/lib.rs`), if `autostart_buffer` is `true` while Screen Recording TCC permission (`CGPreflightScreenCaptureAccess()`) is `"not-determined"` or `"denied"`, defer autostart instead of booting into `EngineState::Error` or triggering an unprompted OS dialog before the window loads; show the guided permission banner in `StudioView` (noting the macOS 13-14 relaunch requirement after granting Screen Recording).
  - On manual start, if Screen Recording permission is denied, abort engine start with a clear actionable error (do not silently buffer black frames).
  - If Microphone is enabled (`capture_microphone = true`) while Microphone permission is denied, still start screen + internal audio capture (if `capture_system_audio` is enabled) and populate `audio_error` with an actionable message pointing to Microphone permission instead of blocking the entire clip.

### 4.6 Paths, File Meta Bug Fix, OS Utilities & Packaging (`our call`)
- **Persistent Paths (`src-tauri/src/{settings.rs,clipmeta.rs,media/recorder.rs,media/library.rs}`)**:
  - `#[cfg(target_os = "macos")]` resolves `$HOME/Library/Application Support/KAGE/` for `settings.json` and `clip_meta.json`, `$HOME/Library/Caches/KAGE/{thumbs,exports}/`, and `$HOME/Movies/KAGE/` for clips.
  - Update `src-tauri/tauri.conf.json` `assetProtocol.scope` to include `$MOVIE/KAGE/**`, `$HOME/Movies/KAGE/**`, and `$CACHE/KAGE/thumbs/**` (or `$APPCONFIG/KAGE/thumbs/**` matching the chosen cache path), and update `DEFAULT_SETTINGS.outputDir` fallback in `src/lib/bridge.ts` to detect macOS browser preview cleanly.
  - Fix `ClipMetaStore::merge_into` (`src-tauri/src/clipmeta.rs:176-188`) to normalize using `Path` components or OS-native separators instead of hardcoding `\` (`format!("{norm_root}\\")`), preventing favorites/tags from breaking on POSIX paths.
  - Update `validate_output_dir` / `validate_external_source_path` in `src-tauri/src/commands.rs` to block macOS system directories (`/System`, `/Library` root except user `~/Library` if needed, `/usr`, `/bin`, `/sbin`) cleanly on macOS.
- **Monitor, Foreground, Privacy Gate, Power, RSS, Disk, Clipboard (`our call`)**:
  - `enumerate_monitors()`: `CGGetActiveDisplayList` + `CGDisplayCopyDisplayMode` returning physical backing `pixelWidth` / `pixelHeight`, refresh rate, primary flag, and Apple GPU adapter name.
  - `foreground.rs` & canonical app ID: `NSWorkspace.shared.frontmostApplication` returns lowercased `executableURL.lastPathComponent` (falling back to `localizedName`) for `ForegroundGame.exe` and `localizedName` for `ForegroundGame.title`. Update `game_folder_name` (`commands.rs:386`) to strip only `.exe` / `.app` instead of splitting at arbitrary dots; privacy gate (`commands.rs:421`, `hotkeys.rs`, `src/lib/privacyGate.ts`) checks `kage` + `finder` prefixes on macOS alongside `explorer` on Windows.
  - `power.rs`: `IOPSCopyPowerSourcesInfo` for `on_battery` + `battery_percent`, `sysctl` (`hw.memsize`) + Mach `host_statistics64` for `total_ram_bytes` / `available_ram_bytes`.
  - `recorder.rs`: `proc_pid_rusage` for `process_rss_bytes()` and `libc::statvfs` for `free_disk_bytes()`.
  - `commands.rs`: `NSPasteboard.general.writeObjects([NSURL(fileURLWithPath:)])` for `copy_clips_to_clipboard` / `copy_clip_to_clipboard`.
- **Shortcuts, Tray, Titlebar & UI Copy**:
  - Keep stored accelerator strings compatible (`Alt+C`, `Alt+R`, `Alt+Shift+C`, which `tauri-plugin-global-shortcut` maps to `Option+C`, `Option+R`, `Option+Shift+C` on macOS) and format display labels as `Option` / `Cmd` in the frontend when running on macOS; update OS-specific error strings in `hotkeys.rs:40` and UI hints in `SettingsView.tsx`, `StudioView.tsx`, `TelemetryView.tsx`, `ProfilesView.tsx`.
  - Configure `kage-tray` in `src-tauri/src/lib.rs` with `.show_menu_on_left_click(cfg!(target_os = "macos"))` so macOS menubar click opens the capture menu as expected while Windows keeps left-click-to-open-deck behavior.
  - Verify custom frameless titlebar (`decorations: false` in `tauri.conf.json`) drag/minimize/maximize/close behavior on macOS and adjust spacing or native traffic-light handling if needed during testing.
- **Packaging (ad-hoc local `.app` / `.dmg` for testing first, user-confirmed)**:
  - Target ad-hoc local `.app` and `.dmg` builds without Apple Developer ID signing, Hardened Runtime, or notarization in this phase. (When moving to public distribution later, add Hardened Runtime, `Entitlements.plist` with `com.apple.security.device.audio-input`, Developer ID signing, and notarization.)
  - Add `src-tauri/Info.plist` (or `bundle.macOS` config in `tauri.conf.json`) with `NSScreenCaptureUsageDescription`, `NSMicrophoneUsageDescription`, `NSAudioCaptureUsageDescription`, `LSMinimumSystemVersion: 13.0`, and configure `bundle.targets` per OS or via CLI (`app`, `dmg` for macOS; `nsis`, `msi` for Windows).
  - Local QA note: ad-hoc signing changes the binary CDHash across rebuilds, so macOS TCC Screen Recording permission may need to be reset/re-granted (`tccutil reset ScreenCapture app.kage.studio` or toggling System Settings) after rebuilding during development.

### 4.7 Phased Implementation Order
1. **Phase 0 (Foundation & Plumbing)**: Install `rustup`; implement macOS paths, `clipmeta.rs` POSIX fix, `tauri.conf.json` scopes + `Info.plist`, `.exe`-free macOS targeting, `EncoderVendor::AppleVideoToolbox`, and `build.rs` Swift static-lib compilation smoke test.
2. **Phase 1 (Core Capture & Zero-BlackHole Dual Audio)**: Implement `ScreenCaptureKit` video + internal audio, `AVCaptureSession` mic + resampler, unified clock + mixer/dual-track AAC (`AudioToolbox`), `VideoToolbox` H.264/HEVC encoder, and `AVAssetWriter` replay flush (`Alt+C`/`Option+C`) + direct writer (`Alt+R`/`Option+R`).
3. **Phase 2 (Library, Trimmer, Export & Clipboard)**: Implement `AVFoundation` probe, JPEG thumbnails, PNG frame extraction, lossless keyframe stream-copy trim/split, size-targeted export, and `NSPasteboard` file copy.
4. **Phase 3 (Permissions, Isolation, Telemetry & Packaging)**: Implement TCC permission IPC + guided UI prompt, `SCContentFilter` per-app audio isolation + `get_audio_sessions`, `NSWorkspace` foreground profiles + `Finder` privacy gate, `IOKit`/`mach`/`proc_pid_rusage`/`statvfs` telemetry, macOS tray/shortcut/copy polish, and `.app`/`.dmg` bundle verification.

---

## 5. What's Left to the Builder

- Exact C-ABI function signatures, callback context lifetime management, and memory ownership contracts across `src-tauri/macos/*.swift` and `src-tauri/src/media/macos_ffi.rs`.
- Bitstream packaging details between `VTCompressionSession` (`CMSampleBuffer` AVCC length-prefixed NALUs vs Annex-B start codes) and `AVAssetWriterInput` passthrough (`CMVideoFormatDescription`).
- Exact lock-free/bounded PCM ring and `AudioConverter` resampler buffer sizes to avoid audio callbacks blocking `SCStream` or `AVCaptureAudioDataOutput` queues.
- Specific `VTCompressionSession` properties (`AllowFrameReordering = false`, `RealTime = true`, keyframe interval aligned to `target_fps`, bitrate/data-rate limits).
- Concrete test organization across `npm test`, `cargo test --features headless-sim`, and macOS hardware integration checks.
