<p align="center">
  <img src="design/exports/kage-wordmark.png" alt="KAGE Studio wordmark and monogram" width="520">
</p>

<h3 align="center">Lightweight Instant Replay &amp; Direct MP4 Capture Studio for Windows &amp; macOS</h3>

<p align="center">
  <em>Now officially supporting <strong>macOS 13.0+</strong> (with native internal system audio + microphone capture and zero BlackHole required) alongside <strong>Windows 10 &amp; 11</strong>. Rebuilt from the ground up for low memory overhead, zero background telemetry, GPU hardware encoding, and an editorial obsidian deck.</em>
</p>

---

## Overview

**KAGE** (`KAGE Studio`) is a native desktop screen capture studio built with **Rust** and **Tauri v2**, powered by native OS media frameworks on each platform:

- **Windows 10 &amp; 11**: **Direct3D 11 Desktop Duplication**, **Windows Media Foundation**, and **WASAPI** loopback + microphone capture.
- **macOS 13.0+ (Ventura and newer)**: **ScreenCaptureKit**, **Apple VideoToolbox**, **AVCaptureSession**, **CoreAudio Process Taps** (macOS 14.2+), **AudioToolbox**, and **AVFoundation**, with **built-in internal system audio + microphone recording without BlackHole or any third-party virtual audio driver**.

It combines two capture workflows inside a single lightweight GPU pipeline:

1. **Instant Replay (`Alt + C` on Windows / `Option + C` on macOS)**: Keeps the last 15 to 300 seconds of GPU-encoded H.264/HEVC frames inside a bounded circular RAM buffer and flushes them instantaneously to MP4 without interrupting gameplay or stealing window focus.
2. **Direct MP4 Recording (`Alt + R` on Windows / `Option + R` on macOS)**: Streams long-form screen + audio recordings straight to disk with zero replay ring overhead when disarmed, or shares the live hardware encoder when Replay Buffer is already armed.

| Studio Deck (Armed) | Signal Flow Telemetry |
| :---: | :---: |
| ![KAGE Studio Armed](docs/screenshots/studio-armed.png) | ![KAGE Signal Flow Telemetry](docs/screenshots/telemetry-pipeline.png) |

| Lossless Clip Trimmer | Clip Library &amp; Batch Actions |
| :---: | :---: |
| ![KAGE Clip Trimmer](docs/screenshots/clip-trimmer.png) | ![KAGE Clip Library](docs/screenshots/library-grid.png) |

| Settings &amp; Pipeline Controls |
| :---: |
| ![KAGE Settings Pipeline](docs/screenshots/settings-pipeline.png) |

---

## Key Features

- **Native macOS &amp; Windows Support**:
  - **macOS 13.0+**: Hardware-accelerated **Apple VideoToolbox** H.264/HEVC encoding, native Overlay window chrome with top-left traffic lights, SF Pro / SF Mono typography, menu bar tray controls, and guided Screen Recording + Microphone privacy setup.
  - **Windows 10/11**: Zero-copy **NVIDIA NVENC**, **AMD AMF**, and **Intel Quick Sync** hardware encoding over Direct3D 11 textures, frameless obsidian chrome, and tray working-set trimming (`SetProcessWorkingSetSizeEx`).
- **Built-In Internal Audio + Microphone (Zero BlackHole on macOS)**:
  - Capture internal desktop/game audio, microphone audio, or both at once directly from the GUI with independent `0%` to `100%` gain sliders, synchronized single-track mix or separate AAC tracks, and monotonic drift tracking.
  - Includes per-app audio isolation (Include / Exclude targets via WASAPI on Windows and CoreAudio Process Taps / ScreenCaptureKit on macOS) and automatic echo protection against macOS audio router/mixer utilities (such as Vorssaint, SoundSource, eqMac, and Background Music).
- **Krisp-Style AI Voice Noise Suppression & Live A/B Mic Test**:
  - Offline 48 kHz **RNNoise** neural speech denoiser (~`0.1%` CPU, zero steady-state allocations) removes mechanical keyboard clacks, mouse clicks, and fan hum, paired with an **80 Hz High-Pass Rumble Filter**, **Natural / Krisp Studio / Esports Max** presets, **Auto Neural VAD** or **Manual dB (`-70..-10 dB`)** Voice Activity Gate, and a **Live A/B Mic Loopback Test** to audition **Raw Mic (Before)** vs **AI Denoised (After)** in real time.
- **Soundboard & Virtual Mic**:
  - Unlimited sound slots (WAV / MP3 / OGG / FLAC, any length, drag & drop to add) with an in-app waveform trimmer, per-sound volume, "press again to stop" (or restart), and global hotkeys that require Alt, Ctrl or Win on Windows and Option, Ctrl or Cmd on macOS (e.g. `Alt + 1` / `Option + 1`, Stop all on `Alt + 0` / `Option + 0`). Friends hear the sounds through **VB-Audio Virtual Cable**: KAGE mixes your AI-denoised mic and the sounds into **CABLE Input**, and you pick **CABLE Output** as your mic in Discord or Valorant. On macOS, KAGE recommends **BlackHole 2ch** (**VB-Cable** also works, with about 100 ms more delay): pick the same device as your mic in Discord. Fully optional: with it off, nothing extra runs.
- **Direct MP4 Recording (`Alt + R` / `Option + R`)**: Start and stop continuous MP4 recordings with a single hotkey or deck toggle via a dedicated bounded writer (`IMFSinkWriter` on Windows, `AVAssetWriter` on macOS).
- **Automatic Encoder GPU (Windows)**: On laptops with two GPUs, KAGE encodes on the discrete GPU while plugged in, returns to the display GPU if frames are lost, and only uses the CPU when no GPU encoder works (with a visible warning).
- **Low RAM Footprint**: Bounded `RollingRingBuffer`, disk-backed JPEG thumbnail cache (`%APPDATA%\KAGE\thumbs\` on Windows, `~/Library/Caches/KAGE/thumbs/` on macOS), and reusable hardware encoder buffers.
- **Lossless Keyframe Stream-Copy Editor**: Trim In/Out points (Copy or Overwrite), Split at Playhead, Fit-to-Size export, and extract full-resolution PNG frame snapshots without re-encoding video.
- **Per-App Profiles &amp; ECO Power Policy**: Map games or apps to dedicated FPS/bitrate/buffer presets, pause capture automatically via Privacy Gate on desktop focus, or shrink ring size under Adaptive ECO battery/RAM rules.
- **100% Offline &amp; Private**: Zero cloud accounts, zero telemetry sockets, and zero background update polling.

---

## Default Keyboard Shortcuts

| Windows | macOS | Action | Behavior |
| :--- | :--- | :--- | :--- |
| `Alt + C` | `Option + C` | **Save Replay** | Flushes the active rolling memory buffer to an MP4 file |
| `Alt + R` | `Option + R` | **Start / Stop Recording** | Streams a continuous MP4 directly to disk (0 extra ring RAM if idle) |
| `Alt + Shift + C` | `Option + Shift + C` | **Arm / Disarm Buffer** | Starts or releases the background rolling memory buffer |

All three hotkeys can be customized with conflict detection and OS rollback in **Settings -&gt; Global Shortcuts**.

---

## Project Architecture

```text
kage/
├── design/                     # FigCraft design file, command generator & PNG/SVG exports
├── src/                        # Modular React 19 + TypeScript + Tailwind v4 desktop deck
│   ├── components/             # TitleBar, Sidebar, TransportBar, GalleryGrid, ClipTrimmerModal
│   ├── views/                  # StudioView, LibraryView, ProfilesView, TelemetryView, SettingsView
│   └── lib/                    # Tauri IPC bridge, platform helpers, virtual grid, selection, ECO policy
└── src-tauri/                  # Native Rust backend + macOS Swift bridge
    ├── tauri.conf.json         # Base Tauri v2 configuration (Windows frameless chrome)
    ├── tauri.macos.conf.json   # macOS Overlay titlebar & native traffic-light configuration
    ├── macos/                  # Statically linked Swift bridge (ScreenCaptureKit, VideoToolbox, CoreAudio, AVFoundation)
    └── src/
        ├── media/              # Windows (DXGI/MFT/WASAPI) & macOS FFI capture, audio mix, lossless MP4 library
        ├── hotkeys.rs          # Global shortcut manager (Windows & macOS)
        ├── commands.rs         # Tauri IPC surface, native file clipboard, permissions & disk telemetry
        ├── settings.rs         # Persistent JSON config (%APPDATA%\KAGE or ~/Library/Application Support/KAGE)
        └── foreground.rs       # Active app detection for profiles & privacy gate
```

---

## System Requirements

### Windows
- **OS**: Windows 10 (1809+) or Windows 11 (64-bit)
- **GPU**: DirectX 11.1 GPU with hardware encode support (NVIDIA NVENC, AMD AMF, or Intel Quick Sync)
- **RAM**: 8 GB recommended (4 GB supported with shorter rolling buffer windows; Direct `Alt + R` recording uses 0 ring memory)

### macOS
- **OS**: macOS 13.0 (Ventura) or newer (macOS 14.2+ recommended for CoreAudio Process Tap per-app audio isolation)
- **Hardware**: Apple Silicon (M1/M2/M3/M4) with hardware VideoToolbox H.264/HEVC encoding
- **Permissions**: **Screen &amp; System Audio Recording** permission (required for video + internal Mac audio, no BlackHole driver needed) and optional **Microphone** permission
- **RAM**: 8 GB recommended (Direct `Option + R` recording uses 0 ring memory)

> **Note for macOS ad-hoc / unsigned builds**: On first launch from the DMG, if macOS shows an unidentified developer warning, right-click `KAGE.app` -> **Open** (or allow it in **System Settings -&gt; Privacy &amp; Security**). When upgrading between ad-hoc builds, if macOS keeps prompting for Screen Recording access, remove the old `KAGE` entry in **System Settings -&gt; Privacy &amp; Security -&gt; Screen &amp; System Audio Recording** (click `-` or run `tccutil reset ScreenCapture app.kage.studio`), re-enable the new `KAGE.app`, then quit (`Cmd + Q`) and reopen KAGE.

---

## Building from Source

### Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) (1.77.2 or newer)
- [Node.js](https://nodejs.org/) (v20+)
- **Windows**: Visual Studio C++ Build Tools with Windows 10/11 SDK
- **macOS**: Xcode Command Line Tools (`xcode-select --install`) with macOS 13.0+ SDK

### Windows Build &amp; Verification

```powershell
# Install dependencies
npm install

# Run frontend typecheck, Vitest unit tests, and Vite bundle
npm run typecheck
npm test
npm run build

# Run Rust tests (headless simulator + Windows native) & Clippy
cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

# Build standalone executable and Windows installers (NSIS / MSI)
npm run tauri build
```

### macOS Build &amp; Verification

```bash
# Install dependencies
npm install

# Typecheck Swift bridge, frontend, and run unit tests
xcrun swiftc -target arm64-apple-macosx13.0 -parse-as-library -module-name KageMacOS -swift-version 5 -warnings-as-errors -sdk "$(xcrun --show-sdk-path)" -typecheck src-tauri/macos/*.swift
npm run typecheck && npm test && npm run build

# Run Rust tests & Clippy
cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

# Build KAGE.app and Apple Silicon DMG installer
npm run tauri:build:mac
```

---

## Credits &amp; Origin

KAGE evolved from [ClipFlow-Dev](https://github.com/drexjgobgt/ClipFlow-Dev), rebranded and engineered with direct MP4 recording, full macOS native ScreenCaptureKit/VideoToolbox/CoreAudio support, COM/DXGI resource leak fixes, working-set RAM optimizations, and a ground-up FigCraft UI overhaul. Licensed under the [MIT License](LICENSE).
