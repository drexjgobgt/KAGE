# KAGE Soundboard + Virtual Mic (Windows) — Design

Date: 2026-12-16 · Status: draft for approval · Platform: Windows only (macOS hides the feature)

## Intent

The user wants a soundboard inside KAGE: any number of slots, each with a custom sound and a
custom global hotkey (always with a modifier, e.g. `Alt+1`). Friends in Discord and in-game
voice chat (Valorant) must hear the sounds, and the user hears them too. The feature is fully
optional: a user who never opens it pays nothing in CPU, RAM or hotkeys. A setup guide inside
the feature walks interested users through the one-time setup, and the soundboard gets its own
sidebar tab.

KAGE's identity is "lightweight, offline, no leaks". This feature has to keep that promise.

## Goals

- Unlimited user-defined slots: name, sound file, hotkey, volume.
- Sounds reach voice chat (Discord, Valorant, anything that picks a mic) via a virtual mic.
- The user hears the sounds in their own headphones (toggleable, with its own volume).
- Own sidebar tab "Soundboard" with an in-tab setup guide and live setup status.
- Zero cost when the feature is off: no threads, no registered slot hotkeys, no decoded audio in RAM.
- Bounded, flat memory when on (verified by soak test).

## Non-goals

- macOS support (tab hidden on macOS).
- Shipping or writing our own virtual audio driver.
- Audio effects (pitch shift, voice changer), downloading sounds from the internet, sound packs store.

## Anti-goals (failure even if it "works")

- Any measurable in-game FPS cost when the soundboard is idle.
- Memory that grows with time or with the number of plays.
- A hotkey that swallows a plain game key (bare `1`, `F`, etc.).
- The user's friends suddenly hearing silence without the user understanding why
  (KAGE closed / virtual mic off while Discord still uses the cable).

## Constraints

- Windows has no user-mode API to create a microphone. A virtual audio cable driver is required.
  We rely on **VB-Audio Virtual Cable** (free/donationware). Its license does not allow bundling
  in our installer, so the user installs it themselves; KAGE detects it and guides them.
- Must not interact with game processes (Vanguard). Pure audio-endpoint I/O only.
- Reuse existing building blocks: global-shortcut registration with swap/rollback
  (`src-tauri/src/hotkeys.rs`, `commands.rs` update_settings), WASAPI capture/render code from the
  v2.3 mic loopback test (`src-tauri/src/media/audio.rs` `run_mic_test`, render client ~L1630),
  `MicDenoiseShared` / `MicDenoiseConfig` (`src-tauri/src/media/denoise.rs`), FigCraft pipeline
  (`design/build_figcraft.mjs`).

## Approaches

| | Approach | Trade-off | Decision |
|---|---|---|---|
| A | KAGE "Virtual Mic" engine: capture the real mic → existing AI Denoise → mix soundboard → render into VB-Cable "CABLE Input". User selects "CABLE Output" as mic in Discord/Valorant. | Needs a one-time VB-Cable install; one always-on audio thread while Virtual Mic is on; if KAGE closes, the cable goes silent. Bonus: Discord/Valorant get KAGE's noise suppression. | **Chosen by the user.** |
| B | Write our own virtual audio driver | Kernel driver, EV signing + Microsoft attestation, anti-cheat risk, months of work for the same result | Rejected |
| C | Play to headphones only (and therefore into clips) | Lightest, but friends never hear it | Rejected by the user (A only) |

## Design

### User-facing behaviour

**Sidebar:** new tab `Soundboard` (between Profiles and Telemetry), Windows only.

**Two independent switches (user decision):**
- **Soundboard** On/Off, default **Off**. Off = slot hotkeys unregistered, mixer/voices idle,
  decoded cache freed.
- **Virtual Mic** On/Off, default **Off**. It can run without the soundboard, as a clean
  (AI-Denoised) mic for Discord/Valorant. Turning the Soundboard off never turns Virtual Mic off.
- **Virtual Mic restores itself on launch (user decision):** if it was On when KAGE last ran, it
  starts again when KAGE starts (including Windows startup via `launch_at_startup`), so Discord /
  Valorant never go silent after a reboot. Cost: one audio thread from login while it is On.
- Both Off = feature costs nothing.

**Setup guide (inside the tab, always reachable, auto-expanded until setup is complete):**
1. Install VB-Audio Virtual Cable (button opens https://vb-audio.com/Cable/ in the browser), then restart Windows if the installer asks.
2. KAGE status line: "VB-Cable detected / not detected" (live re-check button).
3. Turn on Virtual Mic in KAGE (pick your real mic; AI Denoise settings from v2.3 apply).
4. In Discord: Settings → Voice → Input Device = "CABLE Output (VB-Audio Virtual Cable)".
   **Required:** Input Mode = Voice Activity, and turn off Discord's Krisp noise suppression
   (KAGE's AI Denoise already cleans the mic; Discord's Krisp would filter the sounds out).
5. In Valorant: Settings → Audio → Voice Chat → Input Device = "CABLE Output".
   **Required for sounds to reach teammates:** use open mic / voice activation instead of
   push-to-talk. With push-to-talk, sounds only go through while the talk key is held — KAGE
   cannot change that (the game controls it). The guide states this plainly.
6. "Test" button: plays a short chime into the virtual mic and the headphones.
Plus a warning box: "If KAGE is closed or Virtual Mic is off, your friends will hear silence. Switch Discord back to your real mic, or keep KAGE running."

**Virtual Mic card:** On/Off toggle, real-mic device picker (defaults to KAGE's mic setting),
status (Running / No VB-Cable / Mic missing / Error), live level meter (only polled while the tab
is visible, same rules as the v2.3 meter).

**Monitor:** "Hear sounds myself" toggle (default On) + monitor volume. Output = Windows default
playback device. Because KAGE's replay/recording captures desktop audio, monitored sounds also
land in clips; with monitor Off they do not (documented in the UI hint).

**Volume controls (user asked for adjustable soundboard volume):** three levels, all live
(no restart):
- **Volume to friends** — soundboard level mixed into the Virtual Mic (0–100 %).
- **Volume for me** — monitor level in the user's headphones (0–100 %).
- **Per-slot volume** — on each card (0–100 %).

**When Virtual Mic is off or failing** (planner call): slot hotkeys still play to the headphones,
and a small notice says "Friends can't hear this — Virtual Mic is off". So the mixer and voice
table live outside the Virtual Mic thread and feed both outputs.

**Slots:** a grid of cards. Each card: name, file name + duration, hotkey (recorder field), volume
slider (0–100 %), Play/Stop button, Delete (with confirm). "Add sound" creates a slot via file
picker (WAV, MP3, OGG, FLAC). No fixed slot count. Global "Stop all sounds" hotkey (default
`Alt+0`).

**Playback rules:** pressing a slot's hotkey while that slot is playing restarts it. Different
slots overlap up to 8 simultaneous voices; the oldest voice is dropped beyond that. Simple
peak limiter on the mix so overlapping sounds do not clip.

**Tray:** "Virtual Mic: On/Off" item and "Stop all sounds".

### Hotkeys

- Every slot hotkey and Stop-all must include **Alt, Ctrl or Win**. Shift alone is not enough
  (planner call: Shift is held to walk in Valorant, so `Shift+1` would block game input).
  Validation in both UI and backend.
- Conflict check against KAGE's own hotkeys (Save/Record/Toggle) and other slots; reuse the swap-safe register/rollback pattern from `update_settings`.
- Registered only while the master switch is On; unregistered when Off.

### Audio engine (backend, Rust)

- **Sound loading:** on add, copy the file into `%APPDATA%\KAGE\soundboard\` (the slot keeps working if the original moves). Decode with a pure-Rust decoder (e.g. `symphonia`, minimal features for wav/mp3/ogg/flac) to 48 kHz stereo f32, off the audio thread.
- **Limits:** max 15 s per sound (longer files are rejected with a clear message, or trimmed — builder's call, UI must say which); decoded PCM held in an LRU cache capped at 64 MB total; entries evicted are re-decoded on next play (off-thread, first press may lag slightly).
- **Mixer:** lock-free command queue (play slot / stop slot / stop all / volume) from the hotkey thread to the audio threads; preallocated voice table (8 voices) holding `Arc` handles to decoded PCM; zero heap allocation inside the render loops.
- **Virtual Mic thread** (only while Virtual Mic is On): event-driven WASAPI capture of the real mic → `MicDenoise` processing (live config from `MicDenoiseShared`) → add soundboard voices → limiter → WASAPI render to the VB-Cable "CABLE Input" endpoint (found by friendly name containing "CABLE Input"). Thread priority NORMAL (never above), consistent with the v2.2 iGPU findings.
- **Monitor path:** a render stream to the default output that is created when the first voice starts and released ~2 s after the last voice ends, so it costs nothing while idle.
- **Device changes:** if VB-Cable or the mic disappears, the engine stops cleanly, reports status to the UI and retries on a backoff; no tight retry loops.
- **No echo/double capture:** CABLE Input is not the default output, so KAGE's desktop loopback does not capture it. The builder must confirm this and add a guard if the user set CABLE Input as the Windows default output (warn in UI).
- **Shutdown:** all soundboard threads join on master Off, on Virtual Mic Off, and on app exit.

### Settings (persisted in `settings.json`)

`soundboardEnabled`, `virtualMicEnabled`, `virtualMicInputDeviceId`, `soundboardMonitor`,
`soundboardMonitorVolume`, `soundboardFriendsVolume`, `soundboardStopAllHotkey`,
`soundboardSlots: [{ id, name, file, hotkey, volume }]`. New fields default so older
settings files load unchanged.

### UI design

Designed first in FigCraft as a new page "Soundboard v2.4" in `design/build_figcraft.mjs`
(screens: tab empty state with setup guide, set-up state with slots, Virtual Mic card states,
hotkey conflict state), exported to `design/exports/screens/v2.4/`, keeping the obsidian/bronze
language and the v2.2 vocabulary rules (plain words, no jargon outside Telemetry). Then built in
React (`src/views/SoundboardView.tsx`, sidebar entry, types, bridge, simEngine support for browser preview).

### Verification

- Unit tests: hotkey modifier validation + conflict detection, mixer (voice cap, restart, stop-all, limiter), LRU cache bound, decoder rejects/limits, settings defaults.
- Soak test (same script as the v2.2 audit, `soak.ps1` pattern): 15 min with Virtual Mic On and a sound triggered every 10 s → private bytes, handles and threads flat after warm-up; CPU reported. Plus 15 min with soundboard Off must match the v2.3 baseline (feature costs nothing when off).
- Manual: Discord + Valorant hear voice + sounds through CABLE Output; KAGE closed → documented silence.

## Left to the builder

Crate choice for decoding, exact limiter curve, card layout details within the FigCraft design,
retry backoff numbers, how the hotkey recorder field captures combos, error copy wording (within
the plain-language rules).

## Calls I made (planner) — check these

- Master switch default Off; tab visible but inert until turned on.
- 15 s max per sound, 64 MB decoded cache, 8 simultaneous voices.
- Sounds copied into `%APPDATA%\KAGE\soundboard\`.
- Monitor default On; monitored sounds also end up in clips.
- Stop-all default `Alt+0`.
- Virtual Mic reuses KAGE's AI Denoise settings (one set of settings, not a separate one).
- Slot hotkeys still play to headphones when Virtual Mic is off, with a "friends can't hear" notice.
- Shift-only hotkeys rejected; Alt/Ctrl/Win required.
- Recording keeps its own mic pipeline (simpler; extra RNNoise ≈ 0.1 % CPU). Soundboard sounds
  reach clips only through the headphone monitor.

## Build setup

Planner/reviewer: Claude. Builders: Antigravity account 1 (`antigravity` instance), model
Gemini 4 Neon, thought level high. UI designed in FigCraft first.
