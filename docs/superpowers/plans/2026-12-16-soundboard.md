# KAGE Soundboard + Virtual Mic (Windows) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add an optional Windows soundboard (unlimited slots, modifier hotkeys, per-slot volume) and a Virtual Mic (real mic → AI Denoise → + soundboard → VB-Cable "CABLE Input") with its own sidebar tab and setup guide, at zero cost when off.

**Architecture:** A new Rust module `media/soundboard/` with pure, unit-tested pieces (hotkey rules, decoder + LRU cache, mixer + limiter, backoff) and one Windows-only WASAPI file that runs two optional output threads: the Virtual Mic thread (only while Virtual Mic is On) and a lazy Monitor thread (headphones, exits 2 s after idle). Each output thread owns its own `Mixer`; `SoundboardEngine` fans every play/stop command out to both through bounded channels. The React tab talks to dedicated `soundboard_*` Tauri commands; the browser preview uses `simEngine`.

**Tech Stack:** Rust (Tauri v2, `windows` crate WASAPI, `tauri-plugin-global-shortcut`, new dep `symphonia`), React 19 + TS + Tailwind v4, vitest, FigCraft (`design/build_figcraft.mjs`).

**Spec:** `docs/superpowers/specs/2026-12-16-soundboard-design.md` — read it before starting any task.

## Global Constraints

- Windows only. On macOS the tab is hidden and every `soundboard_*` command returns `Err("Soundboard is only available on Windows")`; `headless-sim` uses a fake engine so the UI is testable.
- Hotkeys must contain **Alt, Ctrl or Win**. Shift alone is rejected. Error copy: `"Add Alt, Ctrl or Win to this hotkey (Shift alone is used for walking in games)."`
- Max sound length **15 s**: longer files are **rejected** (not trimmed). Error copy: `"This sound is longer than 15 seconds. Trim it first, then add it again."`
- Accepted files: `.wav .mp3 .ogg .flac`. Files are copied to `%APPDATA%\KAGE\soundboard\<slot-id>.<ext>`.
- Decoded cache cap **64 MB** (counted as `samples * 4` bytes). Max **8** simultaneous voices per mixer; oldest voice dropped beyond that.
- Decoded format: **48 000 Hz, stereo, interleaved f32** (matches `media::audio::SAMPLE_RATE`/`CHANNELS`).
- Defaults: `soundboardEnabled=false`, `virtualMicEnabled=false`, `virtualMicInputDeviceId=None` (falls back to `micDeviceId`), `soundboardMonitor=true`, `soundboardMonitorVolume=80`, `soundboardFriendsVolume=80`, `soundboardStopAllHotkey="Alt+0"`, `soundboardSlots=[]`. Slot volume default 100. Volumes are 0–100.
- No heap allocation inside render loops; audio threads run at NORMAL priority (never raise).
- Virtual Mic restarts on launch when `virtualMicEnabled` was true. Soundboard Off never turns Virtual Mic off.
- VB-Cable endpoint = render endpoint whose friendly name contains `"CABLE Input"` (case-insensitive).
- Device-loss retry backoff: 2000 ms initial, doubling, capped at 30000 ms.
- Monitor stream released **2 s** after the last voice ends.
- UI copy follows v2.2 rules: plain words, no jargon. Tab label `Soundboard`, placed between Profiles and Telemetry.
- Every commit is pushed to `origin main` only by the planner after review; workers commit in their worktree.

## Review Focus

1. **Decoded sound evicted while still playing** — the voice keeps its `Arc<[f32]>` and finishes normally; no crash, no silence. (Task 3 test `evicted_entry_survives_in_live_arc`.)
2. **Hotkey equal to a KAGE hotkey or another slot, or changed via Settings to collide with a slot** — rejected with a message naming the other owner, previous binding kept. (Task 2 tests + Task 6 `update_settings` guard test.)
3. **VB-Cable set as the Windows default output** — Virtual Mic refuses to start with status `CableIsDefaultOutput` instead of echoing the cable into itself. (Task 5 test `status_when_cable_is_default_output`.)
4. **Slot file deleted/moved on disk after import, or corrupt file** — play reports `"Sound file is missing. Add it again."`, slot card shows the error, nothing panics. (Task 3 test `decode_missing_file_returns_missing_error`.)
5. **Rapid repeated presses (hold-repeat) of one hotkey** — restarts the same voice, never stacks more than one voice per slot, never exceeds 8. (Task 4 test `same_slot_restart_does_not_stack`.)

---

### Task 1: Settings fields

**Files:**
- Modify: `src-tauri/src/settings.rs`
- Test: `src-tauri/src/settings.rs` (existing `mod tests`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
  #[serde(rename_all = "camelCase")]
  pub struct SoundSlot { pub id: String, pub name: String, pub file: String, pub hotkey: Option<String>, pub volume: u32 }
  // New Settings fields (all #[serde(default...)]):
  pub soundboard_enabled: bool, pub virtual_mic_enabled: bool,
  pub virtual_mic_input_device_id: Option<String>, pub soundboard_monitor: bool,
  pub soundboard_monitor_volume: u32, pub soundboard_friends_volume: u32,
  pub soundboard_stop_all_hotkey: String, pub soundboard_slots: Vec<SoundSlot>,
  impl Settings { pub fn virtual_mic_device(&self) -> Option<String> } // virtual_mic_input_device_id or mic_device_id
  ```
  `file` is the absolute path of the copied file. `id` is a 12-char lowercase hex string.

- [ ] **Step 1: Write failing tests** `soundboard_defaults_when_missing_from_json` (deserialize a settings JSON with none of the new keys → values equal the Global Constraints defaults) and `virtual_mic_device_falls_back_to_mic_device` (`virtual_mic_input_device_id=None, mic_device_id=Some("x")` → `Some("x")`; when set to `Some("y")` → `Some("y")`).
- [ ] **Step 2:** `cargo test --manifest-path src-tauri/Cargo.toml settings::` → FAIL (fields missing).
- [ ] **Step 3:** Add the struct, fields, serde defaults, `Default` values, `virtual_mic_device()`.
- [ ] **Step 4:** Same command → PASS.
- [ ] **Step 5:** Commit `feat(soundboard): add soundboard settings fields`.

### Task 2: Hotkey rules (pure)

**Files:**
- Create: `src-tauri/src/media/soundboard/mod.rs` (declares submodules), `src-tauri/src/media/soundboard/hotkey_rules.rs`
- Modify: `src-tauri/src/media/mod.rs` (`pub mod soundboard;`)

**Interfaces:**
- Consumes: `crate::hotkeys::{parse, combos_equal}`, `Settings`, `SoundSlot` (Task 1).
- Produces:
  ```rust
  pub const SHIFT_ONLY_ERROR: &str = "Add Alt, Ctrl or Win to this hotkey (Shift alone is used for walking in games).";
  pub fn validate_soundboard_hotkey(accel: &str) -> Result<(), String>;
  /// Owner label of the first binding equal to `accel`, skipping `self_slot_id`.
  /// Labels: "Save replay", "Arm/disarm buffer", "Start/stop recording", "Stop all sounds", or the slot's name.
  pub fn find_conflict(settings: &Settings, accel: &str, self_slot_id: Option<&str>) -> Option<String>;
  ```
  `find_conflict` with `self_slot_id = Some("__stop_all__")` skips the Stop-all binding.

- [ ] **Step 1: Write failing tests:**
  - `accepts_alt_ctrl_win`: `Alt+1`, `Ctrl+Shift+F5`, `Super+K` → `Ok`.
  - `rejects_shift_only_and_bare`: `Shift+1` → `Err(SHIFT_ONLY_ERROR)`; `1` → `Err` (any message); `Alt+` → `Err`.
  - `conflict_with_kage_hotkey`: default settings, `find_conflict(&s, "alt+c", None)` → `Some("Save replay")`.
  - `conflict_with_other_slot_but_not_self`: slots `a{hotkey:"Alt+1", name:"Airhorn"}`; `find_conflict(&s,"Alt+1",None)` → `Some("Airhorn")`; with `Some("a")` → `None`.
  - `conflict_with_stop_all`: `find_conflict(&s,"Alt+0",None)` → `Some("Stop all sounds")`.
- [ ] **Step 2:** `cargo test --manifest-path src-tauri/Cargo.toml soundboard::hotkey_rules` → FAIL.
- [ ] **Step 3:** Implement. Modifier check is on the `+`-split lowercased parts: one of `alt|ctrl|control|super|win|meta`.
- [ ] **Step 4:** Same → PASS.
- [ ] **Step 5:** Commit `feat(soundboard): hotkey modifier and conflict rules`.

### Task 3: Sound import, decode, LRU cache

**Files:**
- Create: `src-tauri/src/media/soundboard/sounds.rs`
- Modify: `src-tauri/Cargo.toml` — add `symphonia = { version = "0.5", default-features = false, features = ["wav", "pcm", "mp3", "ogg", "vorbis", "flac"] }`
- Test: inline `mod tests`, fixtures generated in-test (write a WAV with a tiny helper into `std::env::temp_dir()`).

**Interfaces:**
- Produces:
  ```rust
  pub const MAX_SOUND_SECS: f32 = 15.0;
  pub const CACHE_CAP_BYTES: usize = 64 * 1024 * 1024;
  pub const TOO_LONG_ERROR: &str = "This sound is longer than 15 seconds. Trim it first, then add it again.";
  pub const MISSING_ERROR: &str = "Sound file is missing. Add it again.";
  pub type Pcm = Arc<[f32]>; // 48 kHz stereo interleaved
  pub fn decode_file(path: &Path) -> Result<Pcm, String>;
  pub fn duration_secs(pcm: &[f32]) -> f32; // len / 2 / 48000
  pub fn soundboard_dir() -> PathBuf; // %APPDATA%\KAGE\soundboard (sibling of settings.json dir)
  /// Validates by decoding, then copies into soundboard_dir() as "<id>.<ext>". Returns (copied_path, pcm).
  pub fn import_file(src: &Path, id: &str) -> Result<(PathBuf, Pcm), String>;
  pub struct SoundCache { /* HashMap<String, Pcm> + VecDeque<String> LRU order + bytes */ }
  impl SoundCache {
      pub fn new(cap_bytes: usize) -> Self;
      pub fn get(&mut self, slot_id: &str) -> Option<Pcm>; // marks most-recent
      pub fn insert(&mut self, slot_id: &str, pcm: Pcm);   // evicts LRU until bytes <= cap
      pub fn remove(&mut self, slot_id: &str);
      pub fn clear(&mut self);
      pub fn bytes(&self) -> usize;
  }
  ```
  Unsupported extension error: `"Use a WAV, MP3, OGG or FLAC file."`. Resample with linear interpolation to 48 kHz; mono duplicated to both channels; >2 channels keep the first two.

- [ ] **Step 1: Write failing tests:**
  - `decodes_mono_44k_wav_to_48k_stereo`: 1 s 44 100 Hz mono WAV → `duration_secs` within 0.01 of 1.0, `len % 2 == 0`.
  - `rejects_longer_than_15s`: 16 s WAV → `Err(TOO_LONG_ERROR)`.
  - `rejects_unknown_extension`: `x.txt` → `Err("Use a WAV, MP3, OGG or FLAC file.")`.
  - `decode_missing_file_returns_missing_error`: nonexistent path → `Err(MISSING_ERROR)`.
  - `cache_evicts_least_recent_over_cap`: cap 1000 bytes; insert a(400 B), b(400 B), get(a), insert c(400 B) → b gone, a and c present, `bytes() <= 1000`.
  - `evicted_entry_survives_in_live_arc`: hold a clone of a's `Pcm`, force eviction, clone still readable with original length.
- [ ] **Step 2:** `cargo test --manifest-path src-tauri/Cargo.toml soundboard::sounds` → FAIL.
- [ ] **Step 3:** Implement with symphonia `get_probe()`; error mapping as above.
- [ ] **Step 4:** Same → PASS. Also `cargo build --manifest-path src-tauri/Cargo.toml --release` and note the binary size delta in the commit body.
- [ ] **Step 5:** Commit `feat(soundboard): decode, import and LRU cache sounds`.

### Task 4: Mixer, limiter, backoff (pure)

**Files:**
- Create: `src-tauri/src/media/soundboard/mixer.rs`

**Interfaces:**
- Consumes: `Pcm` (Task 3).
- Produces:
  ```rust
  pub const MAX_VOICES: usize = 8;
  pub enum MixCmd { Play { slot: u64, pcm: Pcm, gain: f32 }, Stop { slot: u64 }, StopAll }
  pub fn slot_key(slot_id: &str) -> u64; // stable hash (FxHash-style or DefaultHasher)
  pub struct Mixer { /* [Option<Voice>; 8], limiter_gain: f32 */ }
  impl Mixer {
      pub fn new() -> Self;
      pub fn apply(&mut self, cmd: MixCmd);           // Play on a playing slot restarts it in place
      pub fn active_voices(&self) -> usize;
      pub fn is_idle(&self) -> bool;
      /// Adds voices * master into `out` (interleaved stereo), then limits so |s| <= 1.0. No allocation.
      pub fn mix_into(&mut self, out: &mut [f32], master: f32);
  }
  pub fn next_backoff_ms(prev: Option<u64>) -> u64; // None→2000, doubles, cap 30000
  ```
  Limiter: block peak `p`; target gain `min(1.0, 0.98 / p)`; drop to target instantly, recover toward 1.0 by `0.0005` per sample; final `clamp(-1.0, 1.0)` safety.

- [ ] **Step 1: Write failing tests:**
  - `plays_and_finishes`: 4-frame pcm all 0.5, gain 1, master 1 → first 8 samples 0.5, then 0.0, `is_idle()` true.
  - `same_slot_restart_does_not_stack`: Play slot 1 ten times → `active_voices() == 1`.
  - `oldest_dropped_beyond_eight`: Play slots 1..=9 → `active_voices() == 8`, slot 1 not playing (send `Stop{slot:1}` changes nothing).
  - `stop_all_clears`: → `is_idle()`.
  - `limiter_never_exceeds_unity`: 8 voices of 1.0 → every output sample `abs() <= 1.0`.
  - `master_and_slot_gain_scale`: pcm 1.0, gain 0.5, master 0.5 → 0.25 (± 1e-6).
  - `backoff_sequence`: `None→2000, 2000→4000, 16000→30000, 30000→30000`.
- [ ] **Step 2:** `cargo test --manifest-path src-tauri/Cargo.toml soundboard::mixer` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Same → PASS.
- [ ] **Step 5:** Commit `feat(soundboard): zero-alloc mixer with limiter`.

### Task 5: WASAPI outputs (Windows) + non-Windows stub

**Files:**
- Create: `src-tauri/src/media/soundboard/output.rs` (`#[cfg(all(windows, not(feature = "headless-sim")))]` real impl; otherwise a fake impl that consumes commands and reports `Running` for UI tests)
- Modify: `src-tauri/src/media/audio.rs` — make `open_endpoint`, `drain_endpoint`, `ComGuard` and a new `open_render_endpoint_by_id(id: Option<&str>)` (generalise existing `open_render_endpoint`) `pub(crate)`; no behaviour change for existing callers.

**Interfaces:**
- Consumes: `Mixer`, `MixCmd`, `next_backoff_ms` (Task 4); `MicDenoiseProcessor`, `MicDenoiseShared` (`media/denoise.rs`).
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)] #[serde(rename_all = "kebab-case")]
  pub enum VirtualMicStatus { Off, Starting, Running, NoCable, MicMissing, CableIsDefaultOutput, Error }
  #[derive(Clone, Debug, Serialize)] #[serde(rename_all = "camelCase")]
  pub struct CableInfo { pub detected: bool, pub device_id: Option<String>, pub is_default_output: bool }
  pub fn detect_cable() -> CableInfo;
  pub fn status_for(cable: &CableInfo, mic_ok: bool) -> VirtualMicStatus; // pure
  pub struct OutputShared { pub status: AtomicU8, pub last_error: Mutex<Option<String>>, pub stop: AtomicBool }
  /// Thread body. Loops until stop: capture mic → processor.process_stereo → + mixer (gain friends) → render to cable.
  /// On device loss: status Error/NoCable/MicMissing, sleep next_backoff_ms, retry.
  pub fn run_virtual_mic(mic_id: Option<String>, cmds: Receiver<MixCmd>, friends_gain: Arc<AtomicU32>,
                         denoise: Arc<MicDenoiseShared>, shared: Arc<OutputShared>);
  /// Thread body. Renders mixer (gain monitor) to default output; returns 2 s after mixer.is_idle().
  pub fn run_monitor(cmds: Receiver<MixCmd>, monitor_gain: Arc<AtomicU32>, shared: Arc<OutputShared>);
  ```
  Gains are stored as permille (`volume * 10`). Follow the loop/FIFO structure of `run_mic_test` (`media/audio.rs` ~L1684); reuse its 60 ms render FIFO latency cap. All scratch `Vec`s allocated before the loop with capacity 4096 (mic) / 9600 (fifo).

- [ ] **Step 1: Write failing tests** (pure, run on all targets):
  - `status_when_no_cable`: `CableInfo{detected:false,..}` → `NoCable`.
  - `status_when_cable_is_default_output`: `detected:true,is_default_output:true` → `CableIsDefaultOutput`.
  - `status_when_mic_missing`: detected, not default, `mic_ok=false` → `MicMissing`.
  - `status_ok`: → `Starting`.
- [ ] **Step 2:** `cargo test --manifest-path src-tauri/Cargo.toml soundboard::output` → FAIL.
- [ ] **Step 3:** Implement `detect_cable` (enumerate `eRender` active endpoints, friendly name contains "cable input" case-insensitively; compare id with default `eRender/eConsole`), `status_for`, both thread bodies, and the fake impl.
- [ ] **Step 4:** Same → PASS; also `cargo test --manifest-path src-tauri/Cargo.toml --features headless-sim` → PASS and `cargo clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` clean.
- [ ] **Step 5:** Commit `feat(soundboard): virtual mic and monitor WASAPI outputs`.

### Task 6: Engine, commands, hotkeys, startup, tray

**Files:**
- Modify: `src-tauri/src/media/soundboard/mod.rs` (`SoundboardEngine`), `src-tauri/src/commands.rs`, `src-tauri/src/hotkeys.rs`, `src-tauri/src/lib.rs`

**Interfaces:**
- Consumes: Tasks 1–5.
- Produces (Rust):
  ```rust
  pub struct SoundboardEngine { /* cache: Mutex<SoundCache>, vm: Mutex<Option<(SyncSender<MixCmd>, JoinHandle, Arc<OutputShared>)>>,
                                   monitor: Mutex<Option<...>>, friends_gain/monitor_gain: Arc<AtomicU32>, denoise: Arc<MicDenoiseShared> */ }
  impl SoundboardEngine {
      pub fn new(denoise_cfg: MicDenoiseConfig) -> Self;
      pub fn set_virtual_mic(&self, on: bool, mic_id: Option<String>) -> Result<(), String>; // join on off
      pub fn play(&self, slot: &SoundSlot, monitor_on: bool) -> Result<(), String>; // cache hit → send; miss → decode on spawn_blocking then send
      pub fn stop_all(&self);
      pub fn set_volumes(&self, friends: u32, monitor: u32);
      pub fn set_denoise_config(&self, cfg: MicDenoiseConfig);
      pub fn forget_slot(&self, slot_id: &str); // evict cache
      pub fn release_cache(&self);              // on soundboard Off
      pub fn snapshot(&self) -> SoundboardRuntime;
      pub fn shutdown(&self);                   // joins all threads
  }
  #[derive(Serialize)] #[serde(rename_all = "camelCase")]
  pub struct SoundboardRuntime { pub virtual_mic: VirtualMicStatus, pub virtual_mic_error: Option<String>,
      pub cable: CableInfo, pub playing: usize, pub cache_bytes: usize }
  ```
  Channels: `sync_channel::<MixCmd>(32)`, sent with `try_send` (a full queue drops the command, never blocks the hotkey thread). Monitor thread spawned on demand when `play` finds it absent; its handle is joined/replaced when it has exited. `AppState` gets `pub soundboard: Arc<SoundboardEngine>`.
- Produces (Tauri commands, camelCase args, all return `Result<_, String>`):
  `soundboard_get_state() -> SoundboardRuntime`, `soundboard_set_enabled(enabled: bool) -> Settings`,
  `soundboard_set_virtual_mic(enabled: bool, deviceId: Option<String>) -> Settings`,
  `soundboard_set_audio(monitor: Option<bool>, monitorVolume: Option<u32>, friendsVolume: Option<u32>) -> Settings`,
  `soundboard_add_slot(path: String) -> Settings`, `soundboard_update_slot(id: String, name: Option<String>, hotkey: Option<Option<String>>, volume: Option<u32>) -> Settings`,
  `soundboard_delete_slot(id: String) -> Settings`, `soundboard_set_stop_all_hotkey(hotkey: String) -> Settings`,
  `soundboard_play(id: String) -> ()`, `soundboard_stop_all() -> ()`, `soundboard_test_chime() -> ()` (440→880 Hz 0.4 s sine generated in code, played as a temporary voice), `soundboard_get_meter() -> MicMeterSnapshot`.
- Hotkeys: `hotkeys::register_soundboard(app, &Settings) -> Result<(), String>` and `unregister_soundboard(app, &Settings)`; `on_shortcut` checks soundboard bindings only when `soundboard_enabled`. Slot hotkey changes use the existing `rebind` swap so a failed register keeps the old key.

- [ ] **Step 1: Write failing tests** (pure helpers extracted into `mod.rs`):
  - `update_settings` guard: a fn `kage_hotkey_conflicts_with_soundboard(settings, accel) -> Option<String>` used by `update_settings`; test: slot `Alt+1` "Airhorn", new save hotkey `Alt+1` → `Some("Airhorn")`.
  - `apply_slot_patch_clamps_and_validates`: volume 150 → 100; hotkey `Shift+1` → `Err(SHIFT_ONLY_ERROR)`, settings unchanged; hotkey conflicting with Stop-all → `Err` containing `"Stop all sounds"`.
  - `delete_slot_removes_file_and_entry`: temp file + slot → after `remove_slot(&mut settings, id)` the slot is gone and the file deleted.
- [ ] **Step 2:** `cargo test --manifest-path src-tauri/Cargo.toml soundboard::` → FAIL.
- [ ] **Step 3:** Implement engine, commands (register in `generate_handler!`), `update_settings` guard, hotkey registration, `set_denoise_config` call wherever the mic denoise config is pushed today. `lib.rs` setup: if `virtual_mic_enabled` → `set_virtual_mic(true, s.virtual_mic_device())`; if `soundboard_enabled` → `register_soundboard`. Tray: add `"Virtual Mic: On"/"Virtual Mic: Off"` (id `vmic`, toggles + saves setting) and `"Stop all sounds"` (id `sb_stop`) to `build_tray_menu`; refresh labels on change. `RunEvent::ExitRequested` → `soundboard.shutdown()`.
- [ ] **Step 4:** native + `--features headless-sim` tests PASS, clippy clean.
- [ ] **Step 5:** Commit `feat(soundboard): engine, commands, hotkeys and tray`.

### Task 7: FigCraft design "Soundboard v2.4"

**Files:**
- Modify: `design/build_figcraft.mjs` (new page after "Voice AI Denoise v2.3", node prefix `SB-`), `design/kage_commands.json`, `design/kage-ui.figcraft`
- Create: `design/exports/screens/v2.4/*.png`

**Interfaces:** Screens to draw (1280×800, same sidebar with the new `Soundboard` item between Profiles and Telemetry, obsidian/bronze `C2` palette):
1. `SB-01-Empty-Setup` — both switches Off, setup guide expanded (6 steps from the spec, step 2 status "VB-Cable not detected" + Re-check, warning box about silence), empty slot grid with "Add sound".
2. `SB-02-Ready` — guide collapsed with "Setup complete", Virtual Mic card Running with level meter and mic picker, audio card (Hear sounds myself toggle, Volume for me, Volume to friends), 6 slot cards (name, file · 0:03, hotkey chip, volume slider, Play, Delete), Stop all hotkey `Alt+0`.
3. `SB-03-States` — Virtual Mic card in No VB-Cable / Mic missing / Cable is default output / Error; slot card hotkey conflict ("Conflicts with Save replay"); "Friends can't hear this — Virtual Mic is off" notice; too-long file error.

- [ ] **Step 1:** Add the page to `build_figcraft.mjs`; run `node design/build_figcraft.mjs` → prints command count.
- [ ] **Step 2:** Apply and export with `"%APPDATA%\FigCraft\figcraft-cli.exe" run design/kage_commands.json` then `export` to `design/exports/screens/v2.4/` (same invocation as the v2.3 page).
- [ ] **Step 3:** Open the three PNGs and check: no clipped text, all copy from the spec, no jargon.
- [ ] **Step 4:** Commit `design(soundboard): FigCraft Soundboard v2.4 screens`.

### Task 8: Frontend types, bridge, sim, pure helpers

**Files:**
- Modify: `src/lib/types.ts`, `src/lib/bridge.ts`, `src/lib/simEngine.ts`
- Create: `src/lib/soundboardState.ts`, `src/lib/soundboardState.test.ts`

**Interfaces:**
- Consumes: Task 6 command names/shapes (mirror exactly).
- Produces:
  ```ts
  export interface SoundSlot { id: string; name: string; file: string; hotkey: string | null; volume: number }
  // Settings gains: soundboardEnabled, virtualMicEnabled, virtualMicInputDeviceId: string | null,
  // soundboardMonitor, soundboardMonitorVolume, soundboardFriendsVolume, soundboardStopAllHotkey, soundboardSlots: SoundSlot[]
  export type VirtualMicStatus = "off" | "starting" | "running" | "no-cable" | "mic-missing" | "cable-is-default-output" | "error";
  export interface CableInfo { detected: boolean; deviceId: string | null; isDefaultOutput: boolean }
  export interface SoundboardRuntime { virtualMic: VirtualMicStatus; virtualMicError: string | null; cable: CableInfo; playing: number; cacheBytes: number }
  // bridge.soundboard.{getState,setEnabled,setVirtualMic,setAudio,addSlot,updateSlot,deleteSlot,setStopAllHotkey,play,stopAll,testChime,getMeter}
  // soundboardState.ts:
  export function validateSoundboardHotkey(accel: string): string | null; // null = ok, else the SHIFT_ONLY copy / missing-modifier copy
  export function soundboardConflict(settings: Settings, accel: string, selfSlotId: string | null): string | null;
  export function setupSteps(settings: Settings, rt: SoundboardRuntime): { cable: boolean; virtualMicOn: boolean; complete: boolean };
  export function friendsCanHear(settings: Settings, rt: SoundboardRuntime): boolean; // virtualMicEnabled && rt.virtualMic === "running"
  export function virtualMicStatusLabel(s: VirtualMicStatus): string; // "Off","Starting…","Running","VB-Cable not found","Microphone not found","CABLE Input is set as your speakers","Error"
  ```

- [ ] **Step 1: Write failing tests** in `soundboardState.test.ts` mirroring Task 2 cases (`Alt+1` ok, `Shift+1` → shift copy, `1` → error, conflict with `Alt+C` → `"Save replay"`, self-slot skipped, `Alt+0` → `"Stop all sounds"`), `setupSteps` complete only when cable detected and status running, `friendsCanHear` false when status `no-cable`.
- [ ] **Step 2:** `npx vitest run src/lib/soundboardState.test.ts` → FAIL.
- [ ] **Step 3:** Implement types, helpers, bridge methods (`invoke` names from Task 6), sim engine (in-memory slots, fake runtime cycling `running`).
- [ ] **Step 4:** `npm run typecheck && npm test` → PASS.
- [ ] **Step 5:** Commit `feat(soundboard): frontend types, bridge and helpers`.

### Task 9: Soundboard tab UI

**Files:**
- Create: `src/views/SoundboardView.tsx`, `src/components/HotkeyField.tsx` (extract `parseKeyEvent` + capture button from `SettingsView.tsx`; SettingsView switches to it with no visual change)
- Modify: `src/components/Sidebar.tsx` (`AppTab` adds `"soundboard"`, nav item between profiles and telemetry, hidden when `isMacPlatform()`), `src/components/Icons.tsx` (`IconSoundboard`), `src/App.tsx` (route)

**Interfaces:**
- Consumes: Task 8 helpers and bridge, Task 7 screens as the visual reference.
- Behaviour: matches `SB-01..03`. Meter polling (`getMeter`, 110 ms) and `getState` (1 s) run only while the tab is visible and the window is shown; both stop on tab switch. Add sound uses `@tauri-apps/plugin-dialog` `open({ filters: [{ name: "Audio", extensions: ["wav","mp3","ogg","flac"] }] })`. Delete asks for confirmation. Guide step 1 button opens `https://vb-audio.com/Cable/` with `tauri-plugin-opener`; step 6 calls `testChime`. Guide auto-expanded until `setupSteps(...).complete`. Notice "Friends can't hear this — Virtual Mic is off" when `!friendsCanHear` and soundboard On.

- [ ] **Step 1:** Add a test in `soundboardState.test.ts` only if new logic was needed; otherwise none (view is presentational).
- [ ] **Step 2:** Implement; `npm run typecheck && npm test` → PASS.
- [ ] **Step 3:** `npm run dev`, open the Soundboard tab in the browser preview (sim engine), compare with the v2.4 PNGs; screenshot to `design/exports/screens/v2.4/react-*.png`.
- [ ] **Step 4:** Commit `feat(soundboard): Soundboard tab UI`.

### Task 10: Verification and soak (planner)

- [ ] **Step 1:** `npm run typecheck`, `npm test`, `cargo test` native and `--features headless-sim`, `cargo clippy -- -D warnings` → all PASS; record counts.
- [ ] **Step 2:** `npx tauri build`; run `soak.ps1` 15 min with soundboard + Virtual Mic Off → compare with v2.3 baseline (private bytes, handles, threads, CPU).
- [ ] **Step 3:** 15 min with Virtual Mic On and a sound triggered every 10 s (scripted via `soundboard_play` from a dev hook or tray) → private bytes/handles/threads flat after warm-up.
- [ ] **Step 4:** Manual: CABLE Output in Discord hears voice + sounds; toggling soundboard Off keeps Virtual Mic running; reboot/relaunch restores Virtual Mic.
- [ ] **Step 5:** Before/after table in the release notes; commit, push, release v2.4.0.
