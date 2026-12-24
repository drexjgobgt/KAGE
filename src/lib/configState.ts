import { isIntegratedAdapter } from "./gpu";
import type { AppSettings, EngineStats, MonitorInfo } from "./types";

export type HotkeyField = "hotkeySave" | "hotkeyRecord" | "hotkeyToggle";

export const HOTKEY_ACTION_LABELS: Record<HotkeyField, string> = {
  hotkeySave: "Save Instant Replay",
  hotkeyRecord: "Start / Stop Recording",
  hotkeyToggle: "Turn Replay Buffer On / Off",
};

export interface ActiveConfigSource {
  kind: "profile" | "custom";
  label: string;
  shortLabel: string;
  profileId: string | null;
  differsFromDefault: boolean;
}

export interface EffectiveCaptureTargets {
  targetFps: number;
  bitrateKbps: number;
  maxHeight: number;
}

export interface PendingRestartInfo {
  needsRestart: boolean;
  reasons: string[];
}

export interface IgpuRecommendation {
  show: boolean;
  adapterName: string | null;
}

export function normalizeCodec(codec: string | null | undefined): string {
  const clean = (codec ?? "").trim().toLowerCase().replace(/[^a-z0-9]/g, "");
  if (clean === "h264" || clean === "avc" || clean === "avc1") return "h264";
  if (clean === "hevc" || clean === "h265" || clean === "hvc1") return "hevc";
  return clean;
}

export function formatCodecLabel(codec: string | null | undefined): string {
  const norm = normalizeCodec(codec);
  if (norm === "h264") return "H.264";
  if (norm === "hevc") return "HEVC";
  return (codec ?? "").trim().toUpperCase() || "H.264";
}

function settingsMatchProfile(
  settings: Pick<AppSettings, "bufferSeconds" | "targetFps" | "bitrateKbps" | "codec">,
  profile: { bufferSeconds: number; targetFps: number; bitrateKbps: number; codec: string },
): boolean {
  return (
    settings.bufferSeconds === profile.bufferSeconds &&
    settings.targetFps === profile.targetFps &&
    Math.round(settings.bitrateKbps) === Math.round(profile.bitrateKbps) &&
    normalizeCodec(settings.codec) === normalizeCodec(profile.codec)
  );
}

/**
 * Resolves whether the current global capture settings match a named profile
 * or represent custom global settings (which may differ from the Default profile).
 */
export function resolveActiveConfigSource(
  settings: Pick<
    AppSettings,
    "bufferSeconds" | "targetFps" | "bitrateKbps" | "codec" | "profiles"
  >,
  preferredProfileId: string | null,
): ActiveConfigSource {
  const profiles = settings.profiles ?? [];
  const defaultProfile = profiles.find((p) => p.id === "default") ?? null;

  if (preferredProfileId) {
    const preferred = profiles.find((p) => p.id === preferredProfileId);
    if (preferred && settingsMatchProfile(settings, preferred)) {
      return {
        kind: "profile",
        label: `Profile: ${preferred.name}`,
        shortLabel: preferred.name,
        profileId: preferred.id,
        differsFromDefault:
          defaultProfile !== null && !settingsMatchProfile(settings, defaultProfile),
      };
    }
  }

  if (defaultProfile && settingsMatchProfile(settings, defaultProfile)) {
    return {
      kind: "profile",
      label: `Profile: ${defaultProfile.name}`,
      shortLabel: defaultProfile.name,
      profileId: defaultProfile.id,
      differsFromDefault: false,
    };
  }

  const matched = profiles.find((p) => settingsMatchProfile(settings, p));
  if (matched) {
    return {
      kind: "profile",
      label: `Profile: ${matched.name}`,
      shortLabel: matched.name,
      profileId: matched.id,
      differsFromDefault:
        defaultProfile !== null && !settingsMatchProfile(settings, defaultProfile),
    };
  }

  return {
    kind: "custom",
    label: "Custom Settings",
    shortLabel: "Custom Settings",
    profileId: null,
    differsFromDefault: defaultProfile !== null,
  };
}

/**
 * Computes whether capture runs (or will run) on an integrated GPU.
 * Authoritative from live engine stats while running; falls back to the
 * selected monitor adapter heuristic when idle.
 */
export function detectIntegratedGpu(
  stats: EngineStats,
  settings: Pick<AppSettings, "monitorIndex">,
  monitors: MonitorInfo[],
): { integrated: boolean; adapterName: string | null } {
  if (stats.state !== "idle") {
    const adapter =
      stats.display_adapter && stats.display_adapter !== "-" ? stats.display_adapter : null;
    return { integrated: stats.integrated_gpu, adapterName: adapter };
  }

  const selected =
    monitors.find((m) => m.index === settings.monitorIndex) ??
    monitors.find((m) => m.primary) ??
    monitors[0];
  const adapter = selected?.adapter?.trim() || null;
  return {
    integrated: isIntegratedAdapter(adapter),
    adapterName: adapter,
  };
}

/**
 * Mirrors backend Game Mode caps (`settings.rs` and `recorder.rs`):
 * - Discrete GPU + Game Mode: up to 1080p at 60 fps
 * - Integrated GPU + Game Mode: up to 720p at 30 fps and 6 Mbps
 */
export function getEffectiveCaptureTargets(
  settings: Pick<AppSettings, "targetFps" | "bitrateKbps" | "performanceMode">,
  integratedGpu: boolean,
): EffectiveCaptureTargets {
  if (settings.performanceMode && integratedGpu) {
    return {
      targetFps: Math.min(settings.targetFps, 30),
      bitrateKbps: Math.min(settings.bitrateKbps, 6_000),
      maxHeight: 720,
    };
  }
  if (settings.performanceMode) {
    return {
      targetFps: Math.min(settings.targetFps, 60),
      bitrateKbps: settings.bitrateKbps,
      maxHeight: 1080,
    };
  }
  return {
    targetFps: settings.targetFps,
    bitrateKbps: settings.bitrateKbps,
    maxHeight: 0,
  };
}

/**
 * Compares configured settings against the currently running engine stats to
 * identify changes that require restarting the capture engine.
 */
export function getPendingRestartInfo(
  settings: Pick<
    AppSettings,
    | "targetFps"
    | "bitrateKbps"
    | "codec"
    | "encoderGpu"
    | "performanceMode"
    | "captureSystemAudio"
    | "captureMicrophone"
  >,
  stats: EngineStats,
): PendingRestartInfo {
  if (stats.state === "idle") {
    return { needsRestart: false, reasons: [] };
  }

  const reasons: string[] = [];
  const effective = getEffectiveCaptureTargets(settings, stats.integrated_gpu);

  if (stats.performance_mode !== settings.performanceMode) {
    reasons.push(`Game Mode (${settings.performanceMode ? "On" : "Off"})`);
  } else {
    if (stats.target_fps !== effective.targetFps) {
      reasons.push(`Frame rate (${stats.target_fps} to ${effective.targetFps} fps)`);
    }
    if (Math.round(stats.bitrate_kbps) !== Math.round(effective.bitrateKbps)) {
      reasons.push(
        `Bitrate (${(stats.bitrate_kbps / 1000).toFixed(0)} to ${(effective.bitrateKbps / 1000).toFixed(0)} Mbps)`,
      );
    }
  }

  if (
    stats.encoder.vendor !== "unavailable" &&
    normalizeCodec(stats.encoder.codec) !== normalizeCodec(settings.codec)
  ) {
    reasons.push(
      `Codec (${formatCodecLabel(stats.encoder.codec)} to ${formatCodecLabel(settings.codec)})`,
    );
  }

  if (stats.encoder_gpu !== settings.encoderGpu) {
    reasons.push("Encoder GPU");
  }

  // Turning a source OFF applies live (backend sets its gain to 0); only
  // turning ON a source the engine was started without needs a restart.
  if (settings.captureSystemAudio && !stats.audio_system) {
    reasons.push("Game audio (On)");
  }

  if (settings.captureMicrophone && !stats.audio_mic) {
    reasons.push("Microphone (On)");
  }

  return {
    needsRestart: reasons.length > 0,
    reasons,
  };
}

/** True while video is encoded on the CPU because no GPU encoder works. */
export function isEncodingOnCpu(stats: EngineStats): boolean {
  return stats.state === "buffering" && !stats.encoder.hardware;
}

export function getIgpuRecommendation(
  stats: EngineStats,
  settings: Pick<AppSettings, "performanceMode" | "monitorIndex">,
  monitors: MonitorInfo[],
): IgpuRecommendation {
  const { integrated, adapterName } = detectIntegratedGpu(stats, settings, monitors);
  return {
    show: integrated && !settings.performanceMode,
    adapterName,
  };
}

/**
 * Plain-English reason why Save Replay is currently unavailable, or null when ready.
 */
export function getSaveReplayDisabledReason(
  stats: EngineStats,
  busy: boolean,
  minSeconds = 0.5,
): string | null {
  if (busy) return "Capture engine is busy. Wait a moment and try again.";
  if (stats.state === "error") {
    return "Capture engine stopped with an error. Restart the engine to save replays.";
  }
  if (stats.state === "starting" || stats.state === "recovering") {
    return "Waiting for capture engine to start.";
  }
  if (stats.privacy_active) {
    return "Replay Buffer is paused by Privacy Pause while desktop or KAGE is focused. Switch to a game to resume.";
  }
  const bufferOn =
    (stats.state === "buffering" || stats.state === "flushing") && stats.ring_enabled;
  if (!bufferOn) {
    return "Replay Buffer is off. Turn on Replay Buffer to save instant replays.";
  }
  if (stats.buffered_seconds < minSeconds) {
    return "Recording initial footage. Ready to save in 1 second.";
  }
  return null;
}

/**
 * Checks whether any stored global hotkeys conflict with another shortcut.
 */
export function findHotkeyConflicts(
  settings: Pick<AppSettings, HotkeyField>,
): Record<HotkeyField, string | null> {
  const fields: HotkeyField[] = ["hotkeySave", "hotkeyRecord", "hotkeyToggle"];
  const result: Record<HotkeyField, string | null> = {
    hotkeySave: null,
    hotkeyRecord: null,
    hotkeyToggle: null,
  };

  for (const field of fields) {
    const val = settings[field].trim().toLowerCase();
    if (!val) continue;
    const other = fields.find(
      (f) => f !== field && settings[f].trim().toLowerCase() === val,
    );
    if (other) {
      result[field] = HOTKEY_ACTION_LABELS[other];
    }
  }
  return result;
}

export type MicDenoisePresetId = "natural" | "krisp" | "esports" | "custom";
export type NamedMicDenoisePresetId = Exclude<MicDenoisePresetId, "custom">;

export type MicDenoiseSettingsSlice = Pick<
  AppSettings,
  | "micNoiseSuppression"
  | "micSuppressionStrength"
  | "micVoiceGate"
  | "micGateAuto"
  | "micGateSensitivity"
  | "micGateThresholdDb"
  | "micGateHoldMs"
  | "micHighpassFilter"
>;

export const MIC_DENOISE_PRESET_LABELS: Record<MicDenoisePresetId, string> = {
  natural: "Natural",
  krisp: "Krisp Studio",
  esports: "Esports Max",
  custom: "Custom",
};

const MIC_DENOISE_PRESETS: Record<NamedMicDenoisePresetId, MicDenoiseSettingsSlice> = {
  natural: {
    micNoiseSuppression: true,
    micSuppressionStrength: 65,
    micVoiceGate: true,
    micGateAuto: true,
    micGateSensitivity: 35,
    micGateThresholdDb: -50,
    micGateHoldMs: 160,
    micHighpassFilter: true,
  },
  krisp: {
    micNoiseSuppression: true,
    micSuppressionStrength: 90,
    micVoiceGate: true,
    micGateAuto: true,
    micGateSensitivity: 55,
    micGateThresholdDb: -45,
    micGateHoldMs: 120,
    micHighpassFilter: true,
  },
  esports: {
    micNoiseSuppression: true,
    micSuppressionStrength: 100,
    micVoiceGate: true,
    micGateAuto: true,
    micGateSensitivity: 78,
    micGateThresholdDb: -38,
    micGateHoldMs: 90,
    micHighpassFilter: true,
  },
};

function matchesMicPreset(
  settings: MicDenoiseSettingsSlice,
  preset: MicDenoiseSettingsSlice,
): boolean {
  return (
    settings.micNoiseSuppression === preset.micNoiseSuppression &&
    Math.round(settings.micSuppressionStrength) === preset.micSuppressionStrength &&
    settings.micVoiceGate === preset.micVoiceGate &&
    settings.micGateAuto === preset.micGateAuto &&
    Math.round(settings.micGateSensitivity) === preset.micGateSensitivity &&
    Math.round(settings.micGateThresholdDb) === preset.micGateThresholdDb &&
    Math.round(settings.micGateHoldMs) === preset.micGateHoldMs &&
    settings.micHighpassFilter === preset.micHighpassFilter
  );
}

/**
 * Resolves which named voice AI denoise preset matches the current settings,
 * or `"custom"` when any slider/toggle differs.
 */
export function resolveMicDenoisePreset(
  settings: MicDenoiseSettingsSlice,
): MicDenoisePresetId {
  for (const id of ["natural", "krisp", "esports"] as const) {
    if (matchesMicPreset(settings, MIC_DENOISE_PRESETS[id])) {
      return id;
    }
  }
  return "custom";
}

/**
 * Returns a fresh settings patch for the requested named voice AI denoise preset.
 */
export function getMicDenoisePresetPatch(
  presetId: NamedMicDenoisePresetId,
): MicDenoiseSettingsSlice {
  return { ...MIC_DENOISE_PRESETS[presetId] };
}
