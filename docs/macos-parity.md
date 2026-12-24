# macOS and Windows parity

What each feature does on both systems, and how the macOS side is proven. "E2E" is
`scripts/macos-e2e/run.mjs`: it opens the real app, presses real global hotkeys and measures the
recorded audio.

| Feature | Windows | macOS | Proof on macOS |
|---|---|---|---|
| Sound slots, trim, volume, drag and drop | `soundboard/mod.rs`, `src/lib/bridge.ts` | same code | unit tests |
| Hotkeys while another app is in front | `hotkeys.rs` | same, Option/Ctrl/Cmd | E2E |
| Press again to stop, stop all | `soundboard/mod.rs` | same code | E2E |
| Sounds in headphones | `soundboard/output.rs` (WASAPI) | `output_macos.rs`, `macos_hal.rs` (AUHAL) | E2E: level, gaps |
| Virtual Mic: mic + denoise + sounds | `soundboard/output.rs` to CABLE Input | `output_macos.rs` to BlackHole 2ch (recommended) or VB-Cable | E2E: level, gaps, delay |
| Stops when the cable is the speaker | `soundboard/output.rs` | `output_macos.rs` | E2E |
| Recovers when devices vanish | `soundboard/output.rs` | `macos_hal.rs` `Health` | E2E: coreaudiod restart |
| AI Denoise and Voice Gate | `denoise.rs` | same code | E2E against a Windows reference, 0.5 dB unit test |
| Mic test Raw / Denoised | `audio.rs` | `audio.rs` | E2E |
| Clip mix: 0.707 x (system + mic), hard clamp | `audio.rs` | `KageAudioCapture.swift` | E2E: level |
| Sounds you play are in your clips | WASAPI loopback hears KAGE | `monitor_tap.rs` hands them to the recorder | E2E, with and without the app filter |
| Clips and recordings survive a still screen | capture repeats frames | `KageMediaMux.swift`: a finished or quiet track no longer blocks the others | `macos_mux_*`, `macos_recording_*` tests |
| Mic permission refused | Windows privacy setting | sounds still play in headphones | E2E |

## Differences that remain

- macOS asks for "System Audio Recording" the first time the per-app audio filter is used. Until
  it is answered, clips hold the mic and KAGE's sounds but no app audio.
- While a macOS permission dialog for the microphone or system audio is open, macOS can hold back all
  sound, including KAGE's. It continues once the dialog is answered.
- VB-Cable adds about 100 ms of its own on macOS. BlackHole adds almost none, so KAGE recommends it
  and picks it when both are installed.
