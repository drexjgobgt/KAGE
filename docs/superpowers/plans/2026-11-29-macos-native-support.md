# KAGE macOS Native Support Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship native macOS support inside one self-contained KAGE `.app` so Mac users can capture display video alongside internal system/app audio, microphone, or both simultaneously straight from KAGE's GUI with zero BlackHole setup and low RAM overhead.

**Architecture:** Keep KAGE's cross-platform Rust engine (`CaptureEngine`, `RollingRingBuffer`, `SharedState`, `Settings`, `ClipMetaStore`, Tauri v2 IPC) and React 19 UI intact, and plug a thin Swift static library (`src-tauri/macos/` compiled by `src-tauri/build.rs` and linked over a C-ABI boundary in `src-tauri/src/media/macos_ffi.rs`) into the existing `#[cfg]` platform seams. Video uses `ScreenCaptureKit` (`SCStream`) + `VideoToolbox` (`VTCompressionSession`); internal audio uses `ScreenCaptureKit` (plus CoreAudio Process Tap on macOS 14.2+ or an auxiliary audio-only stream on macOS 13.x for per-app isolation without hiding windows); microphone uses `AVCaptureSession` + `AudioToolbox` `AudioConverter`; MP4 muxing, probing, thumbnailing, lossless trimming, and fit-to-size export use `AVFoundation`.

**Tech Stack:** Rust (`edition = "2021"`, Tauri `2.1.1`), Swift (`swiftc` static library, minimum deployment target macOS `13.0`), Apple system frameworks (`ScreenCaptureKit`, `VideoToolbox`, `AudioToolbox`, `AVFoundation`, `CoreMedia`, `CoreVideo`, `CoreAudio`, `CoreGraphics`, `AppKit`, `IOKit`, `Foundation`), React 19, TypeScript, Vitest.

**Spec:** `docs/superpowers/specs/2026-11-29-macos-native-support-design.md`

---

## Global Constraints

- Minimum macOS deployment target is `13.0` Ventura (`arm64` primary, compatible with Intel Macs on macOS 13+).
- Zero BlackHole, zero custom CoreAudio HAL virtual drivers, and zero external runtime CLI binaries (`ffmpeg` must not be shelled out to).
- Ad-hoc local `.app` / `.dmg` packaging in this phase (no Mac App Store sandbox, Developer ID signing, Hardened Runtime, or notarization).
- Keep Windows code untouched behind `#[cfg(all(windows, not(feature = "headless-sim")))]`, add macOS behind `#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]`, and keep `--features headless-sim` compiling and passing everywhere.
- Zero em dashes anywhere in UI copy, Rust user-facing errors, or docs (`DESIGN.md` R-02).
- Preserve KAGE's warm obsidian design system, honest empty/error states, and zero infinite CSS pulse animations (`DESIGN.md`).

## Review Focus

1. `ClipMetaStore::merge_into` on macOS POSIX `/` paths must retain favorites and tags for clips in game subfolders and external folders instead of pruning them via backslash-only normalization (pinned in Task 1).
2. `game_folder_name` and `AudioIsolationConfig::normalized_targets` on macOS must preserve dotted or spaced app names such as `Godot 4.3` or `Counter-Strike 2` without truncating at `.` or forcing `.exe` (pinned in Task 2).
3. `VideoToolbox` hardware encoder must populate `VideoFormatHeader::sequence_header` (SPS/PPS for H.264, VPS/SPS/PPS for HEVC) and emit an immediate IDR keyframe when `force_key_record` is armed (pinned in Task 4).
4. Non-48 kHz microphone inputs (`16 kHz` mono Bluetooth HFP, `44.1 kHz` USB mic) mixed with `48 kHz` stereo internal audio must resample cleanly and soft-clip loud sums without NaN, overflow distortion, or blocking callbacks (pinned in Task 5).
5. `AVAssetWriter` passthrough muxing must produce valid playable MP4 files for both single mixed audio and dual tracks (`TrackKind::Audio` + `TrackKind::AudioMic`), and `trim_stream_copy` must snap cleanly to the nearest preceding keyframe (pinned in Task 6).

---

## File Structure

- **Create**:
  - `src-tauri/Info.plist`: TCC usage strings (`NSScreenCaptureUsageDescription`, `NSMicrophoneUsageDescription`, `NSAudioCaptureUsageDescription`) and `LSMinimumSystemVersion = 13.0`.
  - `src-tauri/src/media/macos_ffi.rs`: `#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]` safe Rust wrappers over Swift C-ABI exports.
  - `src-tauri/macos/KageBridge.swift`: version check, monotonic clock (`CLOCK_UPTIME_RAW`), `statvfs`, `proc_pid_rusage`, `CGGetActiveDisplayList` monitors, string memory free helper.
  - `src-tauri/macos/KageVideoCapture.swift`: `SCStream` display capture (NV12 `CVPixelBuffer`, `excludesCurrentProcessAudio = true`) + `VTCompressionSession` H.264/HEVC encoder.
  - `src-tauri/macos/KageAudioCapture.swift`: `SCStream` internal audio + macOS 14.2+ `CATapDescription` / macOS 13 auxiliary audio-only stream isolation + `AVCaptureSession` mic + `AudioConverter` resampler/mixer/AAC encoder + device/app enumeration.
  - `src-tauri/macos/KageMediaMux.swift`: `AVAssetWriter` MP4 muxer and streaming direct writer, `AVURLAsset` probe, `AVAssetImageGenerator` JPEG/PNG extraction, `AVAssetReader`/`AVAssetWriter` passthrough trim, hardware fit-to-size export, `NSPasteboard` file copy.
  - `src-tauri/macos/KageSystem.swift`: `NSWorkspace` foreground app, `IOPSCopyPowerSourcesInfo` + `sysctl` + `host_statistics64`, TCC permission preflight/request/System Settings deep-link.
  - `src/lib/platform.ts` & `src/lib/platform.test.ts`: OS detection, macOS `Option`/`Cmd` shortcut label formatter, OS-aware app target normalizer, preview default output directory.
- **Modify**:
  - `src-tauri/Cargo.toml`: add `libc = "0.2"` under `[target.'cfg(target_os = "macos")'.dependencies]`.
  - `src-tauri/build.rs`: compile `src-tauri/macos/*.swift` via `swiftc -emit-library -static` and emit framework/rpath link flags on macOS (skipped on `--features headless-sim`).
  - `src-tauri/tauri.conf.json`: add `$MOVIE/KAGE/**`, `$HOME/Movies/KAGE/**`, `$CACHE/KAGE/thumbs/**` to `assetProtocol.scope`, and `bundle.macOS` (`minimumSystemVersion`, `infoPlist` or auto-bundled `Info.plist`).
  - `package.json`: add `tauri:build:mac` script (`tauri build --bundles app,dmg`).
  - `src-tauri/src/{settings,clipmeta,commands,hotkeys,foreground,power,lib}.rs` and `src-tauri/src/media/{mod,recorder,audio,library}.rs`.
  - `src/lib/{types,bridge,privacyGate,privacyGate.test}.ts`, `src/App.tsx`, `src/views/{StudioView,SettingsView,TelemetryView,ProfilesView}.tsx`.

---

### Task 1: Rust Toolchain Setup, macOS Persistent Paths, `Info.plist`, `EncoderVendor` & POSIX `clipmeta` Fix

**Files:**
- Create: `src-tauri/Info.plist`
- Modify: `src-tauri/src/settings.rs:274-282`
- Modify: `src-tauri/src/clipmeta.rs:170-211`
- Modify: `src-tauri/src/media/recorder.rs:35-67,762-770`
- Modify: `src-tauri/src/media/library.rs:339-347,370-388`
- Modify: `src-tauri/src/commands.rs:250-267,327-357`
- Modify: `src-tauri/tauri.conf.json:35-62`
- Modify: `src/lib/types.ts:6-11,207-213`

**Interfaces:**
- Produces:
  - `EncoderVendor::AppleVideoToolbox` (serializes as `"apple-videotoolbox"`, label `"Apple VideoToolbox"`) in `src-tauri/src/media/recorder.rs` and `src/lib/types.ts`.
  - `Settings::config_path()`, `ClipMetaStore` `store_path()`, `ProbeCache::path()`, `thumb_cache_dir()`, `exports_cache_dir()`, and `default_output_dir()` resolving macOS `~/Library/Application Support/KAGE`, `~/Library/Caches/KAGE`, and `~/Movies/KAGE`.
  - POSIX-safe `ClipMetaStore::merge_into(&mut self, root_dir: &Path, clips: &mut [ClipMetadata])`.

- [ ] **Step 1: Verify or install `rustup` toolchain and run baseline checks**

Run `which cargo || curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y` followed by:
`npm test && cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim`
Expected: Frontend Vitest suite and Rust `headless-sim` tests pass on baseline before edits.

- [ ] **Step 2: Write failing tests for POSIX `ClipMetaStore::merge_into`, macOS paths, and macOS system-dir guards**

Add tests in `src-tauri/src/clipmeta.rs` (`merge_into_preserves_posix_subfolder_and_external_entries`), `src-tauri/src/settings.rs` (`macos_config_path_uses_application_support`), `src-tauri/src/media/recorder.rs` (`apple_videotoolbox_vendor_serializes`, `macos_default_output_dir_uses_movies`), and `src-tauri/src/commands.rs` (`rejects_macos_system_directories` under `#[cfg(target_os = "macos")]`):
```rust
#[test]
fn merge_into_preserves_posix_subfolder_and_external_entries() {
    let root = std::env::temp_dir().join(format!("kage-posix-{}", std::process::id()));
    let sub = root.join("valorant");
    std::fs::create_dir_all(&sub).unwrap();
    let clip_path = sub.join("KAGE_Replay_1.mp4").to_string_lossy().to_string();
    let external_path = "/tmp/other-folder/clip.mp4".to_string();
    let stale_in_root = root.join("deleted.mp4").to_string_lossy().to_string();
    // Pre-populate store with clip_path, external_path, stale_in_root; call merge_into(&root, &mut [clip_meta_for(clip_path)]);
    // Assert clip_path and external_path survive while stale_in_root is pruned.
}
```

- [ ] **Step 3: Run tests to verify they fail**

Run: `cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim merge_into_preserves_posix_subfolder`
Expected: FAIL because `merge_into` still normalizes `/` to `\` and fails prefix matching against `root_dir`, and `AppleVideoToolbox` / macOS paths do not exist yet.

- [ ] **Step 4: Implement macOS persistent paths, POSIX `merge_into` fix, `EncoderVendor::AppleVideoToolbox`, `Info.plist`, and `tauri.conf.json` scopes**

- Fix `ClipMetaStore::merge_into` in `src-tauri/src/clipmeta.rs` using `Path::new(path).starts_with(root_dir)` on non-Windows (and keeping case-insensitive path comparison on Windows).
- Add `#[cfg(target_os = "macos")]` branches using `$HOME` (`std::env::var("HOME")`) in `Settings::config_path()`, `clipmeta::store_path()`, `ProbeCache::path()`, `thumb_cache_dir()`, `exports_cache_dir()`, and `default_output_dir()`.
- Update `validate_output_dir` and `validate_external_source_path` in `src-tauri/src/commands.rs` with `#[cfg(target_os = "macos")]` guards blocking `/System`, `/usr`, `/bin`, `/sbin`, and `/Library` root (while allowing `$HOME/Library/...`).
- Add `EncoderVendor::AppleVideoToolbox` in `src-tauri/src/media/recorder.rs` and `"apple-videotoolbox": "Apple VideoToolbox"` in `src/lib/types.ts`.
- Create `src-tauri/Info.plist` with `LSMinimumSystemVersion` (`13.0`), `NSScreenCaptureUsageDescription`, `NSMicrophoneUsageDescription`, and `NSAudioCaptureUsageDescription`, and update `src-tauri/tauri.conf.json` (`assetProtocol.scope` adding `$MOVIE/KAGE/**`, `$HOME/Movies/KAGE/**`, `$CACHE/KAGE/thumbs/**`; add `bundle.macOS` with `minimumSystemVersion: "13.0"`).

- [ ] **Step 5: Run tests to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim && npm run typecheck`
Expected: PASS on all Rust `headless-sim` tests and TypeScript typecheck.

- [ ] **Step 6: Commit**

```bash
git add src-tauri/Info.plist src-tauri/tauri.conf.json src-tauri/src/settings.rs src-tauri/src/clipmeta.rs src-tauri/src/commands.rs src-tauri/src/media/recorder.rs src-tauri/src/media/library.rs src/lib/types.ts
git commit -m "feat(macos): add macOS storage paths, Info.plist, VideoToolbox vendor, and POSIX clipmeta fix"
```

---

### Task 2: Cross-Platform App Naming, `Finder` Privacy Gate & macOS UI Helpers

**Files:**
- Create: `src/lib/platform.ts`
- Create: `src/lib/platform.test.ts`
- Modify: `src-tauri/src/media/audio.rs:49-68,1966-2005`
- Modify: `src-tauri/src/commands.rs:381-425,1600-1691`
- Modify: `src-tauri/src/hotkeys.rs:21-44,248-395`
- Modify: `src/lib/privacyGate.ts:78-88`
- Modify: `src/lib/privacyGate.test.ts:136-154`
- Modify: `src/lib/bridge.ts:115-177`
- Modify: `src/views/SettingsView.tsx`
- Modify: `src/views/StudioView.tsx`
- Modify: `src/views/TelemetryView.tsx`
- Modify: `src/views/ProfilesView.tsx`

**Interfaces:**
- Produces:
  - `src/lib/platform.ts`: `isMacPlatform(): boolean`, `formatHotkeyLabel(accel: string, mac?: boolean): string`, `normalizeAppTargetInput(raw: string, mac?: boolean): string`, `defaultPreviewOutputDir(mac?: boolean): string`.
  - Rust `game_folder_name(exe: &str) -> Option<String>` stripping `.exe` / `.app` only (not arbitrary dots).
  - Cross-platform privacy gate matching `kage`, `explorer`, and `finder`.

- [ ] **Step 1: Write failing Rust & Vitest tests for app identifiers, `.exe`-free macOS targets, `Finder` privacy gate, and `Option`/`Cmd` formatting**

- In `src/lib/platform.test.ts`: test `formatHotkeyLabel("Alt+C", true) === "Option+C"`, `formatHotkeyLabel("Alt+Shift+C", true) === "Option+Shift+C"`, `formatHotkeyLabel("Alt+R", false) === "Alt+R"`, `normalizeAppTargetInput("Discord", true) === "discord"`, `normalizeAppTargetInput("Discord", false) === "discord.exe"`.
- In `src/lib/privacyGate.test.ts`: assert `shouldGateForForeground("Finder") === true` and `shouldGateForForeground("KAGE") === true`.
- In `src-tauri/src/commands.rs` tests: assert `game_folder_name("Godot 4.3") == Some("godot-4-3".into())` and `game_folder_name("Minecraft.app") == Some("minecraft".into())`, plus `privacy_gate_matches_finder_and_kage`.
- In `src-tauri/src/media/audio.rs` tests: assert `AudioIsolationConfig::normalized_targets(&["Discord".into()])` does not append `.exe` on non-Windows (`#[cfg(not(windows))]`).

- [ ] **Step 2: Run tests to verify they fail**

Run: `npm test && cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim`
Expected: FAIL on missing `src/lib/platform.ts`, `Finder` returning `false`, `game_folder_name("Godot 4.3")` truncating to `"godot-4"`, and `normalized_targets` appending `.exe`.

- [ ] **Step 3: Implement cross-platform naming, privacy gate, and UI formatting**

- Gate `.exe` suffix appending to `#[cfg(windows)]` in `AudioIsolationConfig::normalized_targets` (`src-tauri/src/media/audio.rs`).
- Update `game_folder_name` in `src-tauri/src/commands.rs` to strip trailing `.exe` or `.app` case-insensitively instead of splitting at `rfind('.')`.
- Update `privacy_should_gate` (`commands.rs`), `hotkeys.rs` focus checks, and `shouldGateForForeground` (`src/lib/privacyGate.ts`) to match `kage`, `explorer`, and `finder` (case-insensitive prefix).
- Update `hotkeys::validate` error copy (`hotkeys.rs:40`) so it does not say "Windows reserves bare keys" on macOS.
- Create `src/lib/platform.ts` and update `bridge.ts`, `SettingsView.tsx`, `StudioView.tsx`, `TelemetryView.tsx`, `ProfilesView.tsx` to display `Option`/`Cmd` shortcut labels, macOS-appropriate hints (`Finder`/`macOS` instead of `Windows desktop` / `DXGI` / `.exe`), and `.exe`-free app target entry on macOS (zero em dashes).

- [ ] **Step 4: Run tests and typecheck to verify pass**

Run: `npm test && npm run typecheck && cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim`
Expected: PASS across all Vitest, TypeScript, and Rust `headless-sim` tests.

- [ ] **Step 5: Commit**

```bash
git add src/lib/platform.ts src/lib/platform.test.ts src/lib/privacyGate.ts src/lib/privacyGate.test.ts src/lib/bridge.ts src/views/ src-tauri/src/media/audio.rs src-tauri/src/commands.rs src-tauri/src/hotkeys.rs
git commit -m "feat(macos): support macOS app identifiers, Finder privacy gate, and Option/Cmd UI copy"
```

---

### Task 3: Swift Static Library Build Plumbing (`build.rs`) & Core C-ABI FFI Foundation

**Files:**
- Create: `src-tauri/macos/KageBridge.swift`
- Create: `src-tauri/src/media/macos_ffi.rs`
- Modify: `src-tauri/Cargo.toml`
- Modify: `src-tauri/build.rs`
- Modify: `src-tauri/src/media/mod.rs`
- Modify: `src-tauri/src/media/recorder.rs:323-350,772-775,4117-4250`

**Interfaces:**
- Produces:
  - Swift `@_cdecl` exports in `KageBridge.swift`:
    - `kage_mac_bridge_version() -> u32`
    - `kage_mac_uptime_hns() -> i64`
    - `kage_mac_free_disk_bytes(path_utf8: *const c_char) -> i64` (`-1` on error)
    - `kage_mac_process_rss_bytes() -> u64`
    - `kage_mac_enumerate_monitors_json() -> *mut c_char` (JSON array of `MonitorInfo` using `CGGetActiveDisplayList` + `CGDisplayCopyDisplayMode` physical `pixelWidth` / `pixelHeight`)
    - `kage_mac_free_cstring(ptr: *mut c_char)`
  - Rust module `src-tauri/src/media/macos_ffi.rs` exposing safe wrappers (`bridge_version()`, `uptime_hns()`, `free_disk_bytes()`, `process_rss_bytes()`, `enumerate_monitors()`).

- [ ] **Step 1: Write failing native macOS test for Swift bridge linkage, RSS, disk space, and monitor enumeration**

In `src-tauri/src/media/macos_ffi.rs` (`#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]`):
```rust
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
```

- [ ] **Step 2: Configure `build.rs` + `Cargo.toml` and write `KageBridge.swift` + `macos_ffi.rs`**

- Add `#[cfg(all(target_os = "macos"))]` Swift compilation in `src-tauri/build.rs` (skipping when `CARGO_FEATURE_HEADLESS_SIM` is present): collect `src-tauri/macos/*.swift`, rerun-if-changed directives, invoke `swiftc` targeting host/target arch (`-target arm64-apple-macosx13.0` or `x86_64-apple-macosx13.0`) with `-emit-library -static -parse-as-library -module-name KageMacOS -o $OUT_DIR/libkage_macos.a`, emit `cargo:rustc-link-search=native=$OUT_DIR`, `cargo:rustc-link-lib=static=kage_macos`, framework links (`ScreenCaptureKit`, `VideoToolbox`, `AudioToolbox`, `AVFoundation`, `CoreMedia`, `CoreVideo`, `CoreAudio`, `CoreGraphics`, `AppKit`, `IOKit`, `Foundation`), and Swift stdlib search path (`xcode-select`/toolchain `usr/lib/swift/macosx` + `/usr/lib/swift`).
- Implement `KageBridge.swift`, `macos_ffi.rs`, and wire `QpcClock`, `free_disk_bytes`, `process_rss_bytes`, and `enumerate_monitors` in `recorder.rs` under `#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]`.

- [ ] **Step 3: Run both native macOS and `headless-sim` tests to verify linkage and pass**

Run:
`cargo test --manifest-path src-tauri/Cargo.toml swift_bridge_links_and_reports_host_metrics`
`cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim`
Expected: PASS on both native macOS Swift-linked tests and `headless-sim` tests.

- [ ] **Step 4: Commit**

```bash
git add src-tauri/Cargo.toml src-tauri/build.rs src-tauri/macos/KageBridge.swift src-tauri/src/media/macos_ffi.rs src-tauri/src/media/mod.rs src-tauri/src/media/recorder.rs
git commit -m "feat(macos): compile and link Swift static bridge via build.rs"
```

---

### Task 4: macOS Screen Capture & Hardware `VideoToolbox` Encoder (`SCStream` + `VTCompressionSession`)

**Files:**
- Create: `src-tauri/macos/KageVideoCapture.swift`
- Modify: `src-tauri/src/media/macos_ffi.rs`
- Modify: `src-tauri/src/media/recorder.rs:1500-1505,4115-4150`

**Interfaces:**
- Consumes: `compute_canvas_dimensions`, `SharedState`, `VideoFormatHeader`, `EncodedPacket`, `TrackKind::Video`, `EncoderVendor::AppleVideoToolbox` (`recorder.rs`), `kage_mac_uptime_hns` (`KageBridge.swift`).
- Produces:
  - Swift `@_cdecl` API:
    - `kage_mac_vt_test_encode_nv12(codec: u8, width: u32, height: u32, bitrate_kbps: u32, fps: u32, force_key: bool, out_header: *mut KageByteBuf, out_pkt: *mut KageByteBuf, out_is_key: *mut bool, out_err: *mut *mut c_char) -> bool` (hardware `VTCompressionSession` test entry point)
    - `kage_mac_video_start(config: KageVideoConfig, ctx: *mut c_void, on_header: KageHeaderCb, on_packet: KagePacketCb, on_error: KageErrorCb) -> *mut c_void`
    - `kage_mac_video_request_keyframe(handle: *mut c_void)`
    - `kage_mac_video_set_privacy(handle: *mut c_void, paused: bool)`
    - `kage_mac_video_stop(handle: *mut c_void)`
  - `#[cfg(all(target_os = "macos", not(feature = "headless-sim")))] mod mac` in `recorder.rs` with `capture_loop` (and `use mac as platform` dispatch).

- [ ] **Step 1: Write failing native test for `VideoToolbox` H.264 & HEVC hardware encoding (Review Focus #3)**

In `src-tauri/src/media/recorder.rs` (`#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]`):
```rust
#[test]
fn videotoolbox_encodes_synthetic_nv12_and_emits_sequence_header() {
    for codec in [Codec::H264, Codec::Hevc] {
        let (header, pkt, is_key) = super::mac::test_encode_synthetic_nv12(codec, 640, 360, 4_000, 60, true)
            .expect("VideoToolbox encode should succeed");
        assert!(!header.is_empty(), "SPS/PPS/VPS header must be populated");
        assert!(!pkt.is_empty());
        assert!(is_key, "force_keyframe must yield an IDR packet");
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml videotoolbox_encodes_synthetic_nv12`
Expected: FAIL because `mod mac` and `KageVideoCapture.swift` do not exist yet.

- [ ] **Step 3: Implement `KageVideoCapture.swift`, `macos_ffi.rs` video bindings, and `mod mac::capture_loop`**

- In `KageVideoCapture.swift`:
  - Configure `VTCompressionSessionCreate` with `kCMVideoCodecType_H264` or `kCMVideoCodecType_HEVC`, `RealTime = true`, `AllowFrameReordering = false`, `MaxKeyFrameInterval = target_fps`, `AverageBitRate = bitrate_kbps * 1000`, and extract AVCC/HVCC parameter sets (`CMVideoFormatDescriptionGetH264ParameterSetAtIndex` / `HEVC`) into Annex-B or length-prefixed format consistently for `VideoFormatHeader::sequence_header` + `AVAssetWriterInput` (documented in `KageMediaMux.swift` in Task 6).
  - Configure `SCStream` (`SCContentFilter(display:excludingWindows:[])` keeping all windows visible) with `CVPixelFormatType_420YpCbCr8BiPlanarVideoRange`, physical backing dimensions (`CGDisplayCopyDisplayMode` when `max_height == 0`, else `compute_canvas_dimensions`), `minimumFrameInterval = CMTime(value: 1, timescale: target_fps)`, and `excludesCurrentProcessAudio = true`.
  - Feed `CMSampleBuffer` `CVImageBuffer` directly into `VTCompressionSessionEncodeFrame` with zero CPU pixel readback, honoring `force_key_record` and `privacy_gate`.
- In `recorder.rs`: implement `mod mac::capture_loop` pushing `EncodedPacket`s into `RollingRingBuffer` and/or `direct_tx` identically to `mod win`, updating `shared.encoder` (`EncoderVendor::AppleVideoToolbox`), `dimensions`, `capture_fps`, `encode_ns_total`, and `EngineState::Buffering`.

- [ ] **Step 4: Run test to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml videotoolbox_encodes_synthetic_nv12`
Expected: PASS for both `Codec::H264` and `Codec::Hevc`.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/macos/KageVideoCapture.swift src-tauri/src/media/macos_ffi.rs src-tauri/src/media/recorder.rs
git commit -m "feat(macos): add ScreenCaptureKit video capture and VideoToolbox hardware encoder"
```

---

### Task 5: Zero-BlackHole Dual Audio Engine (`ScreenCaptureKit` Audio + `AVCaptureSession` Mic + `AudioToolbox` AAC)

**Files:**
- Create: `src-tauri/macos/KageAudioCapture.swift`
- Modify: `src-tauri/macos/KageVideoCapture.swift` (route `SCStream` `.audio` sample buffers to audio coordinator when system audio is enabled without isolation)
- Modify: `src-tauri/src/media/macos_ffi.rs`
- Modify: `src-tauri/src/media/audio.rs:74-81,164-166,1850-1965`

**Interfaces:**
- Consumes: `AudioCapture::start` signature (`audio.rs:89-106`), `AudioDevice`, `AudioSessionApp`, `AudioIsolationConfig`, `TrackKind::{Audio, AudioMic}`, `SAMPLE_RATE = 48_000`, `CHANNELS = 2`, `AAC_BYTES_PER_SECOND = 24_000`.
- Produces:
  - Swift `@_cdecl` API:
    - `kage_mac_enumerate_audio_devices_json() -> *mut c_char` (`AVCaptureDevice.DiscoverySession` for `.microphone` / `.external`)
    - `kage_mac_enumerate_audio_sessions_json() -> *mut c_char` (`SCShareableContent` apps -> `executableURL.lastPathComponent` + `localizedName`)
    - `kage_mac_audio_start(...) -> *mut c_void`, `kage_mac_audio_update_gains(...)`, `kage_mac_audio_update_isolation(...)`, `kage_mac_audio_stop(...)`
    - `kage_mac_audio_test_mix_and_aac(...) -> bool` (unit test hook for resampling, soft-clipping, and AAC encoding)
  - `#[cfg(all(target_os = "macos", not(feature = "headless-sim")))] mod imp` in `src-tauri/src/media/audio.rs`.

- [ ] **Step 1: Write failing tests for resampling, soft-clipping mixer, AAC encoding (Review Focus #4), and device enumeration**

In `src-tauri/src/media/audio.rs` (`#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]`):
```rust
#[test]
fn resamples_16khz_mono_and_softclips_mix_into_valid_aac() {
    let aac = super::macos_test_resample_mix_aac(16_000, 1, 1.0, 1.0)
        .expect("resampling + soft-clip + AAC encode should succeed");
    assert!(!aac.is_empty());
    assert!(aac.iter().all(|b| *b != 0) || aac.len() > 2);
}

#[test]
fn enumerates_macos_audio_input_devices_without_panicking() {
    let _devices = super::enumerate_audio_devices();
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --manifest-path src-tauri/Cargo.toml resamples_16khz_mono_and_softclips_mix`
Expected: FAIL because `macos_test_resample_mix_aac` and `#[cfg(target_os = "macos")] mod imp` are not implemented yet.

- [ ] **Step 3: Implement `KageAudioCapture.swift`, `macos_ffi.rs` audio bindings, and `audio.rs` macOS `mod imp`**

- Internal audio: capture `48 kHz` stereo float32 PCM from `SCStream` (`capturesAudio = true`, `excludesCurrentProcessAudio = true`).
- Per-app isolation (`audio_app_isolation`): keep primary video `SCStream` visually unfiltered (`capturesAudio = false` while isolation active); on macOS 14.2+ use `CATapDescription` / `AudioHardwareCreateProcessTap` matching `audio_app_targets` by PID; on macOS 13.0-14.1 run an auxiliary `2x2` `1 fps` audio-only `SCStream` with `SCContentFilter` excluding/including target apps; apply updates live when `AudioIsolationConfig::revision` changes.
- Mic audio: capture via `AVCaptureSession` + `AVCaptureAudioDataOutput` honoring `mic_device_id`, resampling non-48 kHz / mono inputs (e.g. 16 kHz HFP, 44.1 kHz USB) via `AudioConverter` into `48 kHz` stereo float32; if Microphone TCC permission is denied while `system` is true, continue video + internal audio and report clear error in `status` (`audio_error`).
- Mix (`game_gain`, `mic_gain` 0..1000) with `tanh` soft-clipping into `TrackKind::Audio`, or encode dual AAC streams (`TrackKind::Audio` + `TrackKind::AudioMic`) via `AudioToolbox` `AudioConverter` (`kAudioFormatMPEG4AAC`, 48 kHz, stereo, 192 kbps) when `separate_audio_tracks` is true; compute smoothed drift into `drift_tenths_ms`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml resamples_16khz_mono_and_softclips_mix && cargo test --manifest-path src-tauri/Cargo.toml enumerates_macos_audio_input_devices`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/macos/KageAudioCapture.swift src-tauri/macos/KageVideoCapture.swift src-tauri/src/media/macos_ffi.rs src-tauri/src/media/audio.rs
git commit -m "feat(macos): add ScreenCaptureKit internal audio, AVCaptureSession mic, and AudioToolbox AAC mixer"
```

---

### Task 6: `AVFoundation` MP4 Muxer, Direct Writer, Library, Trimmer, Export & `NSPasteboard` Clipboard

**Files:**
- Create: `src-tauri/macos/KageMediaMux.swift`
- Modify: `src-tauri/src/media/macos_ffi.rs`
- Modify: `src-tauri/src/media/recorder.rs:4117-4140` (`mod mac::{mux, run_direct_writer}`)
- Modify: `src-tauri/src/media/library.rs:578,2017`
- Modify: `src-tauri/src/commands.rs:1506-1583` (`mod clipboard`)

**Interfaces:**
- Consumes: `VideoFormatHeader`, `EncodedPacket`, `ProbeResult`, `FitExportPlan`, `compute_fit_to_size_plan` (`library.rs`), `vt_test_encode_nv12` / `audio_test_mix_and_aac` (in tests).
- Produces:
  - Swift `@_cdecl` API for: MP4 batch mux (`mux`), streaming direct writer (`writer_open`, `writer_append`, `writer_finish`), `probe_mp4`, `extract_frame` (JPEG/PNG), `trim_stream_copy`, `export_fit_to_size`, and `copy_files_to_clipboard` (`NSPasteboard`).
  - macOS `mod imp` in `library.rs`, `mod mac::{mux, run_direct_writer}` in `recorder.rs`, and `mod clipboard` in `commands.rs`.

- [ ] **Step 1: Write failing round-trip MP4 mux, probe, thumbnail, PNG snapshot, trim, and fit-export tests (Review Focus #5)**

In `src-tauri/src/media/library.rs` (`#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]`):
```rust
#[test]
fn avfoundation_mux_probe_thumbs_trim_and_fit_export_roundtrip() {
    // 1. Encode synthetic 2s H.264 video + 1-track and 2-track (Audio + AudioMic) AAC packets.
    // 2. Call recorder::mac::mux(...) -> verify playable MP4 exists and probe() returns ~2.0s, has_audio == true, 640x360.
    // 3. Call extract_thumbnail() (JPEG <= 360px) and extract_frame_png() (valid PNG header).
    // 4. Call trim_stream_copy(..., 0.5, 1.5) -> verify valid MP4, duration > 0.4s, snapped_start_seconds <= 0.5.
    // 5. Call export_fit_to_size(..., 0.0, 2.0, 1.0) -> verify file size <= target_bytes.
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml avfoundation_mux_probe_thumbs_trim_and_fit_export_roundtrip`
Expected: FAIL because `KageMediaMux.swift` and macOS `library::imp` / `recorder::mac::mux` do not exist yet.

- [ ] **Step 3: Implement `KageMediaMux.swift`, `macos_ffi.rs`, `recorder.rs` mux/direct writer, `library.rs` `mod imp`, and `commands.rs` `NSPasteboard` clipboard**

- In `KageMediaMux.swift`:
  - `AVAssetWriter` (`AVFileType.mp4`, `shouldOptimizeForNetworkUse = false`) with passthrough `AVAssetWriterInput` (`outputSettings: nil`) for video + 1 or 2 AAC audio inputs (`CMVideoFormatDescription` from SPS/PPS/VPS + `CMAudioFormatDescription` for 48 kHz stereo AAC-LC).
  - `AVURLAsset` probe returning duration, width, height, fps, `has_audio`.
  - `AVAssetImageGenerator` (`requestedTimeToleranceBefore/After = .zero`, `appliesPreferredTrackTransform = true`) producing scaled `<=360 px` JPEG and full-res PNG.
  - `AVAssetReader` + `AVAssetWriter` passthrough trim snapping `start` to nearest preceding sync sample (`CMSampleBuffer` without `kCMSampleAttachmentKey_NotSync`) and returning `snapped_start_seconds`.
  - `AVAssetReader` + `AVAssetWriter` hardware transcode honoring `FitExportPlan` (`width`, `height`, `video_bitrate_bps`, `audio_bitrate_bps`).
  - `NSPasteboard.general.clearContents()` + `writeObjects([NSURL(fileURLWithPath:)])` for Finder/Discord paste support.

- [ ] **Step 4: Run test to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml avfoundation_mux_probe_thumbs_trim_and_fit_export_roundtrip`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/macos/KageMediaMux.swift src-tauri/src/media/macos_ffi.rs src-tauri/src/media/recorder.rs src-tauri/src/media/library.rs src-tauri/src/commands.rs
git commit -m "feat(macos): add AVFoundation muxer, direct writer, trimmer, exporter, and NSPasteboard clipboard"
```

---

### Task 7: macOS Foreground, Power/ECO, TCC Permissions, Deferred Autostart & Menubar Tray

**Files:**
- Create: `src-tauri/macos/KageSystem.swift`
- Modify: `src-tauri/src/media/macos_ffi.rs`
- Modify: `src-tauri/src/foreground.rs`
- Modify: `src-tauri/src/power.rs`
- Modify: `src-tauri/src/commands.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src/lib/types.ts`
- Modify: `src/lib/bridge.ts`
- Modify: `src/lib/platform.ts`
- Modify: `src/lib/platform.test.ts`
- Modify: `src/App.tsx`
- Modify: `src/views/StudioView.tsx`
- Modify: `src/views/SettingsView.tsx`

**Interfaces:**
- Produces:
  - Rust structs & IPC commands:
    - `MacPermissionsStatus { screen_recording: String, microphone: String }` (`"granted" | "denied" | "not-determined"`)
    - `get_macos_permissions() -> Result<MacPermissionsStatus, String>`
    - `request_macos_permission(kind: String) -> Result<bool, String>`
    - `open_macos_privacy_settings(kind: String) -> Result<(), String>`
  - Frontend helper in `src/lib/platform.ts`: `needsScreenPermissionBanner(isMac: boolean, perms: MacPermissionsStatus | null): boolean` and `MacPermissionsStatus` mirror in `src/lib/types.ts`.
  - Native macOS `get_foreground_game()` / `foreground_exe()` (`NSWorkspace`), `read_power_state()` (`IOPSCopyPowerSourcesInfo` + `sysctl` + `host_statistics64`), deferred `autostart_buffer` when Screen Recording TCC is missing, and `.show_menu_on_left_click(cfg!(target_os = "macos"))` tray behavior.

- [ ] **Step 1: Write failing Rust & Vitest tests for permissions IPC, power state, and UI permission helper**

- In `src-tauri/src/power.rs` (`#[cfg(all(test, target_os = "macos", not(feature = "headless-sim")))]`): assert `read_power_state().unwrap().total_ram_bytes > 0` and `battery_percent <= 100`.
- In `src-tauri/src/commands.rs`: test `get_macos_permissions()` returns valid statuses (`"granted" | "denied" | "not-determined"`).
- In `src/lib/platform.test.ts`: test `needsScreenPermissionBanner(true, { screenRecording: "not-determined", microphone: "granted" }) === true` and `false` on non-Mac or when `"granted"`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `npm test && cargo test --manifest-path src-tauri/Cargo.toml read_power_state`
Expected: FAIL because macOS system wrappers and permission IPC commands do not exist yet.

- [ ] **Step 3: Implement `KageSystem.swift`, Rust bindings, startup/tray hooks, and UI permission guidance**

- `KageSystem.swift`: `NSWorkspace.shared.frontmostApplication` (`executableURL?.lastPathComponent` + `localizedName`), `IOPSCopyPowerSourcesInfo`, `sysctl` (`hw.memsize`) + `host_statistics64`, `CGPreflightScreenCaptureAccess()`, `CGRequestScreenCaptureAccess()`, `AVCaptureDevice.authorizationStatus(for: .audio)`, `AVCaptureDevice.requestAccess(for: .audio)`, and `NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:...")!)`.
- Wire `foreground.rs`, `power.rs`, 3 permission commands in `commands.rs` + `lib.rs` (returning `"granted"` on Windows/sim).
- In `src-tauri/src/lib.rs`: check Screen Recording permission before running `autostart_buffer` on macOS (skip silently if not granted so app boots to guided UI banner instead of error), and set `.show_menu_on_left_click(cfg!(target_os = "macos"))` on `TrayIconBuilder`.
- In `src/App.tsx`, `src/views/StudioView.tsx`, and `src/views/SettingsView.tsx`: add guided TCC permission banner with Grant / Open System Settings actions + macOS 13-14 relaunch note, plus Bluetooth HFP mic hint in Settings audio section (zero em dashes).

- [ ] **Step 4: Run tests to verify pass**

Run: `npm test && npm run typecheck && cargo test --manifest-path src-tauri/Cargo.toml && cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/macos/KageSystem.swift src-tauri/src/media/macos_ffi.rs src-tauri/src/foreground.rs src-tauri/src/power.rs src-tauri/src/commands.rs src-tauri/src/lib.rs src/lib/ src/App.tsx src/views/StudioView.tsx src/views/SettingsView.tsx
git commit -m "feat(macos): add TCC permissions, foreground/power telemetry, deferred autostart, and tray behavior"
```

---

### Task 8: Ad-Hoc `.app`/`.dmg` Packaging & End-to-End Verification

**Files:**
- Modify: `src-tauri/tauri.conf.json`
- Modify: `package.json`

**Interfaces:**
- Produces:
  - `npm run tauri:build:mac` building `src-tauri/target/release/bundle/macos/KAGE.app` and `.dmg`.
  - Verified `.app/Contents/Info.plist` containing `NSScreenCaptureUsageDescription`, `NSMicrophoneUsageDescription`, `NSAudioCaptureUsageDescription`, and `LSMinimumSystemVersion`.

- [ ] **Step 1: Configure `tauri.conf.json` macOS bundle settings and `package.json` script**

- Ensure `src-tauri/tauri.conf.json` keeps Windows `nsis`/`msi` targets intact while `bundle.macOS` sets `minimumSystemVersion: "13.0"` and `signingIdentity: null` (ad-hoc local testing), and add `"tauri:build:mac": "tauri build --bundles app,dmg"` in `package.json`.

- [ ] **Step 2: Run full static, unit, clippy, and bundle verification gates**

Run sequentially:
1. `npm run typecheck`
2. `npm test`
3. `npm run build`
4. `cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim`
5. `cargo test --manifest-path src-tauri/Cargo.toml`
6. `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`
7. `npm run tauri:build:mac`
Expected: Every command exits `0` with zero warnings and produces `.app` and `.dmg` bundles.

- [ ] **Step 3: Inspect generated `.app/Contents/Info.plist` and verify zero em dashes across modified UI/Rust files**

Run:
`plutil -p src-tauri/target/release/bundle/macos/KAGE.app/Contents/Info.plist | grep -E "NSScreenCapture|NSMicrophone|NSAudioCapture|LSMinimumSystemVersion"`
`grep -rn "—" src/ src-tauri/src/ docs/superpowers/ structure.md || echo "no-em-dash"`
Expected: All 4 plist keys present and `"no-em-dash"` printed.

- [ ] **Step 4: Commit & record manual Mac QA checklist**

```bash
git add src-tauri/tauri.conf.json package.json
git commit -m "build(macos): configure ad-hoc .app and .dmg bundle targets"
```
Manual QA verification on host Mac after launch:
- Grant Screen Recording + Microphone (relaunch if macOS 13-14; run `tccutil reset ScreenCapture app.kage.studio` if testing fresh grant after ad-hoc rebuild).
- Verify 4 audio matrix clips via `Option+C` and `Option+R`: internal only, mic only, internal + mic mixed, and dual-track `separateAudioTracks` (plus per-app `Include`/`Exclude` verifying excluded app windows stay visible in video).
- Verify Trimmer playback, lossless Trim/Split, PNG snapshot, fit-to-size export, and Finder Cmd+V clipboard paste.
