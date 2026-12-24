/**
 * TypeScript mirrors of the Rust structs in `src-tauri/src/media/*` and
 * `src-tauri/src/settings.rs`.
 */

export type EncoderVendor =
  | "nvenc"
  | "amd-amf"
  | "intel-qsv"
  | "apple-videotoolbox"
  | "media-foundation-software"
  | "unavailable";

export type EngineStateName =
  | "idle"
  | "starting"
  | "buffering"
  | "flushing"
  | "recovering"
  | "error";

export interface EncoderInfo {
  vendor: EncoderVendor;
  friendly_name: string;
  codec: string;
  hardware: boolean;
  adapter_name: string;
  dedicated_vram_mb: number;
}

/** Which GPU encodes. Capture always runs on the GPU that drives the display. */
export type EncoderGpu = "auto" | "display" | "discrete";

export interface EngineStats {
  state: EngineStateName;
  encoder: EncoderInfo;
  width: number;
  height: number;
  target_fps: number;
  bitrate_kbps: number;
  performance_mode: boolean;
  integrated_gpu: boolean;
  encoder_gpu: EncoderGpu;
  /** GPU that drives the captured display; `encoder.adapter_name` is the GPU that encodes. */
  display_adapter: string;
  display_vram_mb: number;
  capture_fps: number;
  buffer_seconds: number;
  buffered_seconds: number;
  ring_bytes: number;
  ring_frames: number;
  process_rss_bytes: number;
  encode_ms_avg: number;
  gpu_submit_ms_avg: number;
  dropped_frames: number;
  device_resets: number;
  audio_system: boolean;
  audio_mic: boolean;
  audio_drift_ms: number;
  audio_error: string | null;
  mic_denoise_active?: boolean;
  mic_input_db?: number;
  mic_vad_prob?: number;
  mic_gate_open?: boolean;
  privacy_active: boolean;
  ring_enabled: boolean;
  uptime_seconds: number;
  last_error: string | null;
  recording_active: boolean;
  recording_seconds: number;
  recording_bytes: number;
  recording_path: string | null;
}

export interface ClipMetadata {
  id: string;
  path: string;
  file_name: string;
  title: string;
  duration_seconds: number;
  size_bytes: number;
  created_unix_ms: number;
  width: number;
  height: number;
  fps: number;
  has_audio: boolean;
  game: string | null;
  thumbnail: string | null;
  favorite: boolean;
  tags: string[];
  external?: boolean;
  preview_url?: string;
}

export interface TrimResult {
  path: string;
  file_name: string;
  duration_seconds: number;
  size_bytes: number;
  elapsed_ms: number;
  snapped_start_seconds: number;
}

export interface FitExportResult {
  path: string;
  file_name: string;
  duration_seconds: number;
  size_bytes: number;
  target_bytes: number;
  width: number;
  height: number;
  video_bitrate_kbps: number;
  elapsed_ms: number;
  copied_to_clipboard: boolean;
}

export interface SplitResult {
  partA: TrimResult;
  partB: TrimResult;
}

export interface ClipSavedPayload {
  clip: ClipMetadata;
  flushMs: number;
  triggeredBy: "hotkey" | "record-hotkey" | "record-ui" | "ui" | "tray" | string;
  openTrimmer?: boolean;
}

export interface MonitorInfo {
  index: number;
  name: string;
  width: number;
  height: number;
  refresh_hz: number;
  primary: boolean;
  adapter: string;
}

export interface AudioDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

export type AudioIsolationMode = "include" | "exclude";

export interface AudioSessionApp {
  pid: number;
  exe: string;
  displayName: string;
  active: boolean;
  hasAudioSession?: boolean;
}

export type MicTestMode = "off" | "processed" | "raw";

export interface MicMeterSnapshot {
  active: boolean;
  denoiseActive: boolean;
  inputDb: number;
  outputDb: number;
  vadProb: number;
  gateOpen: boolean;
  testActive?: boolean;
  testMode?: MicTestMode;
  testError?: string | null;
}

export interface SoundSlot {
  id: string;
  name: string;
  file: string;
  hotkey: string | null;
  volume: number;
  trimStartMs: number;
  trimEndMs: number | null;
  durationMs?: number | null;
}

export interface SoundWaveform {
  durationMs: number;
  peaks: number[];
}

export type VirtualMicStatus =
  | "off"
  | "starting"
  | "running"
  | "no-cable"
  | "mic-missing"
  | "cable-is-default-output"
  | "error";

export interface CableInfo {
  detected: boolean;
  deviceId: string | null;
  isDefaultOutput: boolean;
  /** Microphone name to pick in voice apps, when the cable has one name for both ends (macOS). */
  inputName: string | null;
}

export interface SoundboardRuntime {
  virtualMic: VirtualMicStatus;
  virtualMicError: string | null;
  cable: CableInfo;
  playing: number;
  cacheBytes: number;
}

export interface AppSettings {
  bufferSeconds: number;
  targetFps: number;
  bitrateKbps: number;
  codec: "h264" | "hevc";
  encoderGpu: EncoderGpu;
  monitorIndex: number;
  captureSystemAudio: boolean;
  captureMicrophone: boolean;
  outputDir: string;
  hotkeySave: string;
  hotkeyToggle: string;
  hotkeyRecord: string;
  openTrimmerAfterSave: boolean;
  minimizeToTray: boolean;
  autostartBuffer: boolean;
  playSaveSound: boolean;
  alwaysOnTop: boolean;
  profiles: CaptureProfile[];
  profileMap: ProfileMapEntry[];
  autoSwitchProfiles: boolean;
  launchAtStartup: boolean;
  autoCleanupDays: number;
  organizeByGame: boolean;
  autosaveOnGameExit: boolean;
  performanceMode: boolean;
  privacyPauseWhenUnfocused: boolean;
  gameVolume: number;
  micVolume: number;
  micDeviceId?: string | null;
  micNoiseSuppression: boolean;
  micSuppressionStrength: number;
  micVoiceGate: boolean;
  micGateAuto: boolean;
  micGateSensitivity: number;
  micGateThresholdDb: number;
  micGateHoldMs: number;
  micHighpassFilter: boolean;
  audioAppIsolation: boolean;
  audioAppMode: AudioIsolationMode;
  audioAppTargets: string[];
  separateAudioTracks: boolean;
  adaptiveEco: boolean;
  ecoBatteryThresholdPct: number;
  ecoRamFreeGbs: number;
  soundboardEnabled: boolean;
  virtualMicEnabled: boolean;
  virtualMicInputDeviceId: string | null;
  soundboardMonitor: boolean;
  soundboardMonitorVolume: number;
  soundboardFriendsVolume: number;
  soundboardStopAllHotkey: string;
  /** Pressing a playing sound's hotkey again stops it (true) or restarts it (false). */
  soundboardRepressStops: boolean;
  soundboardSlots: SoundSlot[];
}

export interface PowerState {
  onBattery: boolean;
  batteryPercent: number;
  availableRamBytes: number;
  totalRamBytes: number;
}

export interface CaptureProfile {
  id: string;
  name: string;
  bufferSeconds: number;
  targetFps: number;
  bitrateKbps: number;
  codec: "h264" | "hevc";
}

export interface ProfileMapEntry {
  profileId: string;
  exeName: string;
}

export interface ForegroundGame {
  exe: string;
  title: string;
}

export type MacPermissionState = "granted" | "denied" | "not-determined";

export interface MacPermissionsStatus {
  screenRecording: MacPermissionState;
  microphone: MacPermissionState;
}

export const VENDOR_LABEL: Record<EncoderVendor, string> = {
  nvenc: "NVIDIA NVENC",
  "amd-amf": "AMD AMF",
  "intel-qsv": "Intel Quick Sync",
  "apple-videotoolbox": "Apple VideoToolbox",
  "media-foundation-software": "MF Software",
  unavailable: "Unavailable",
};
