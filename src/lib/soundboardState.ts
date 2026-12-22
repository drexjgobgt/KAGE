import { isMacPlatform } from "./platform";
import { soundboardCopy, type SoundboardCopy } from "./soundboardCopy";
import type { AppSettings, SoundSlot, SoundboardRuntime, VirtualMicStatus } from "./types";

const [MODIFIERS, EXAMPLE_HOTKEY] = isMacPlatform()
  ? ["Option, Ctrl or Cmd", "Option+1"]
  : ["Alt, Ctrl or Win", "Alt+1"];

export const SHIFT_ONLY_ERROR = `Add ${MODIFIERS} to this hotkey (Shift alone is used for walking in games).`;

export const MISSING_MODIFIER_ERROR = `Add ${MODIFIERS} to this hotkey (for example, ${EXAMPLE_HOTKEY}).`;

export const INVALID_HOTKEY_ERROR = `Press ${MODIFIERS} plus a key (for example, ${EXAMPLE_HOTKEY}).`;

export const MISSING_FILE_ERROR = "Sound file is missing. Add it again.";

export const UNSUPPORTED_FORMAT_ERROR = "Use a WAV, MP3, OGG or FLAC file.";

export const MIN_TRIM_SPAN_MS = 50;
export const SUGGEST_TRIM_THRESHOLD_MS = 15_000;

export const AUDIO_FILE_RE = /\.(wav|mp3|ogg|flac)$/i;
export const VIDEO_FILE_RE = /\.(mp4|m4v|mov)$/i;

export const STOP_ALL_SLOT_ID = "__stop_all__";

export const VB_CABLE_URL = "https://vb-audio.com/Cable/";

const REQUIRED_MODIFIERS = new Set([
  "alt",
  "option",
  "ctrl",
  "control",
  "win",
  "super",
  "meta",
  "cmd",
  "command",
]);

const ALL_MODIFIERS = new Set([...REQUIRED_MODIFIERS, "shift"]);

function normalizeModifier(token: string): string | null {
  switch (token) {
    case "alt":
    case "option":
      return "alt";
    case "ctrl":
    case "control":
      return "ctrl";
    case "shift":
      return "shift";
    case "win":
    case "super":
    case "meta":
    case "cmd":
    case "command":
      return "win";
    default:
      return null;
  }
}

function canonicalCombo(accel: string): string | null {
  const rawParts = accel.split("+");
  if (rawParts.length === 0 || rawParts.some((p) => p.trim() === "")) {
    return null;
  }
  const mods = new Set<string>();
  const keys: string[] = [];
  for (const raw of rawParts) {
    const lower = raw.trim().toLowerCase();
    const mod = normalizeModifier(lower);
    if (mod) {
      mods.add(mod);
    } else {
      keys.push(lower);
    }
  }
  if (keys.length !== 1) return null;
  const sortedMods = [...mods].sort();
  return [...sortedMods, keys[0]].join("+");
}

export function combosEqual(a: string, b: string): boolean {
  const ca = canonicalCombo(a);
  const cb = canonicalCombo(b);
  if (ca && cb) return ca === cb;
  const na = a.trim().toLowerCase();
  const nb = b.trim().toLowerCase();
  return na.length > 0 && na === nb;
}

/**
 * Validates a Soundboard or Stop-all hotkey.
 * Requires Alt, Ctrl or Win plus a main key; Shift alone is rejected.
 * Returns null if valid, or a plain-language error string.
 */
export function validateSoundboardHotkey(accel: string): string | null {
  const rawParts = accel.split("+");
  if (rawParts.length === 0 || rawParts.some((p) => p.trim() === "")) {
    return INVALID_HOTKEY_ERROR;
  }

  let hasRequiredMod = false;
  let hasShift = false;
  const nonMods: string[] = [];

  for (const raw of rawParts) {
    const token = raw.trim().toLowerCase();
    if (REQUIRED_MODIFIERS.has(token)) {
      hasRequiredMod = true;
    } else if (token === "shift") {
      hasShift = true;
    } else if (!ALL_MODIFIERS.has(token)) {
      nonMods.push(token);
    }
  }

  if (nonMods.length !== 1) {
    return INVALID_HOTKEY_ERROR;
  }
  if (!hasRequiredMod) {
    return hasShift ? SHIFT_ONLY_ERROR : MISSING_MODIFIER_ERROR;
  }
  return null;
}

/**
 * Returns the owner label of the first binding equal to `accel`, skipping `selfSlotId`.
 * Pass `STOP_ALL_SLOT_ID` (`"__stop_all__"`) to skip the Stop-all binding.
 */
export function soundboardConflict(
  settings: Pick<
    AppSettings,
    | "hotkeySave"
    | "hotkeyToggle"
    | "hotkeyRecord"
    | "soundboardStopAllHotkey"
    | "soundboardSlots"
  >,
  accel: string,
  selfSlotId: string | null,
): string | null {
  if (!accel.trim()) return null;

  if (settings.hotkeySave && combosEqual(settings.hotkeySave, accel)) {
    return "Save replay";
  }
  if (settings.hotkeyToggle && combosEqual(settings.hotkeyToggle, accel)) {
    return "Arm/disarm buffer";
  }
  if (settings.hotkeyRecord && combosEqual(settings.hotkeyRecord, accel)) {
    return "Start/stop recording";
  }
  if (
    selfSlotId !== STOP_ALL_SLOT_ID &&
    settings.soundboardStopAllHotkey &&
    combosEqual(settings.soundboardStopAllHotkey, accel)
  ) {
    return "Stop all sounds";
  }
  for (const slot of settings.soundboardSlots) {
    if (slot.id === selfSlotId || !slot.hotkey) continue;
    if (combosEqual(slot.hotkey, accel)) {
      return slot.name;
    }
  }
  return null;
}

export function setupSteps(
  settings: Pick<AppSettings, "virtualMicEnabled">,
  rt: SoundboardRuntime,
): { cable: boolean; virtualMicOn: boolean; complete: boolean } {
  const cable = rt.cable.detected;
  const virtualMicOn = settings.virtualMicEnabled && rt.virtualMic === "running";
  return {
    cable,
    virtualMicOn,
    complete: cable && virtualMicOn,
  };
}

export function friendsCanHear(
  settings: Pick<AppSettings, "virtualMicEnabled">,
  rt: SoundboardRuntime,
): boolean {
  return settings.virtualMicEnabled && rt.virtualMic === "running";
}

export function virtualMicStatusLabel(
  s: VirtualMicStatus,
  copy: SoundboardCopy = soundboardCopy(),
): string {
  switch (s) {
    case "off":
      return "Off";
    case "starting":
      return "Starting…";
    case "running":
      return "Running";
    case "no-cable":
      return "VB-Cable not found";
    case "mic-missing":
      return "Microphone not found";
    case "cable-is-default-output":
      return copy.cableIsSpeakersLabel;
    case "error":
      return "Error";
  }
}

export function extractFileName(filePath: string): string {
  const normalized = filePath.replace(/\\/g, "/");
  const idx = normalized.lastIndexOf("/");
  return idx >= 0 ? normalized.slice(idx + 1) : normalized;
}

export function isAudioFilePath(filePath: string): boolean {
  return AUDIO_FILE_RE.test(filePath.trim());
}

export function isVideoFilePath(filePath: string): boolean {
  return VIDEO_FILE_RE.test(filePath.trim());
}

/** Formats milliseconds as `mm:ss.mmm` (e.g. `00:03.250`, `02:41.000`). */
export function formatMsTimecode(ms: number): string {
  const clamped = Number.isFinite(ms) ? Math.max(0, Math.round(ms)) : 0;
  const millis = clamped % 1000;
  const totalSecs = Math.floor(clamped / 1000);
  const secs = totalSecs % 60;
  const mins = Math.floor(totalSecs / 60);
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}.${String(millis).padStart(3, "0")}`;
}

/**
 * Parses `mm:ss.mmm`, `m:ss.m`, `mm:ss`, `ss.mmm`, or `ss` into integer milliseconds.
 * Returns null for invalid or negative inputs.
 */
export function parseMsTimecode(input: string): number | null {
  const trimmed = input.trim();
  if (!trimmed || trimmed.startsWith("-")) return null;
  const parts = trimmed.split(":");
  if (parts.length > 2) return null;

  if (parts.length === 1) {
    if (!/^\d+(?:\.\d+)?$/.test(parts[0])) return null;
    const secs = Number(parts[0]);
    return Number.isFinite(secs) && secs >= 0 ? Math.round(secs * 1000) : null;
  }

  if (!/^\d+$/.test(parts[0]) || !/^\d+(?:\.\d+)?$/.test(parts[1])) return null;
  const mins = Number(parts[0]);
  const secs = Number(parts[1]);
  if (!Number.isFinite(mins) || !Number.isFinite(secs) || secs >= 60) return null;
  return Math.round((mins * 60 + secs) * 1000);
}

/** Formats milliseconds compactly as `m:ss` or `m:ss.d` (e.g. `0:03.2`, `2:41`). */
export function formatCompactDuration(ms: number, withTenths = false): string {
  const clamped = Number.isFinite(ms) ? Math.max(0, Math.round(ms)) : 0;
  if (withTenths) {
    const totalTenths = Math.round(clamped / 100);
    const tenths = totalTenths % 10;
    const totalSecs = Math.floor(totalTenths / 10);
    const secs = totalSecs % 60;
    const mins = Math.floor(totalSecs / 60);
    return `${mins}:${String(secs).padStart(2, "0")}.${tenths}`;
  }
  const totalSecs = Math.round(clamped / 1000);
  const secs = totalSecs % 60;
  const mins = Math.floor(totalSecs / 60);
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

/** Formats a slot's duration badge, e.g. `0:03.2 / 2:41` when trimmed, or `2:41` when untrimmed. */
export function formatSlotDuration(
  slot: Pick<SoundSlot, "trimStartMs" | "trimEndMs" | "durationMs">,
): string | null {
  const totalMs =
    typeof slot.durationMs === "number" && Number.isFinite(slot.durationMs) && slot.durationMs > 0
      ? Math.round(slot.durationMs)
      : null;
  const startMs = Math.max(0, Math.round(slot.trimStartMs ?? 0));
  const rawEndMs =
    typeof slot.trimEndMs === "number" && Number.isFinite(slot.trimEndMs)
      ? Math.round(slot.trimEndMs)
      : null;
  const effectiveEndMs =
    rawEndMs !== null
      ? totalMs !== null
        ? Math.min(rawEndMs, totalMs)
        : rawEndMs
      : totalMs;

  const isTrimmed =
    startMs > 0 || (rawEndMs !== null && (totalMs === null || rawEndMs < totalMs));

  if (isTrimmed) {
    const trimmedMs =
      effectiveEndMs !== null ? Math.max(0, effectiveEndMs - startMs) : null;
    if (trimmedMs !== null && totalMs !== null) {
      return `${formatCompactDuration(trimmedMs, true)} / ${formatCompactDuration(
        totalMs,
        totalMs < 10_000,
      )}`;
    }
    if (trimmedMs !== null) {
      return formatCompactDuration(trimmedMs, true);
    }
    return null;
  }

  if (totalMs !== null) {
    return formatCompactDuration(totalMs, totalMs < 10_000);
  }
  return null;
}

/** Clamps a trim selection to `[0, durationMs]` while keeping `endMs > startMs + 50 ms` when possible. */
export function clampTrimSelection(
  startMs: number,
  endMs: number,
  durationMs: number,
): { startMs: number; endMs: number } {
  const dur = Math.max(0, Math.round(durationMs));
  if (dur <= MIN_TRIM_SPAN_MS + 1) {
    return { startMs: 0, endMs: dur };
  }
  const minGap = MIN_TRIM_SPAN_MS + 1;
  let s = Math.max(0, Math.min(Math.round(startMs), dur - minGap));
  let e = Math.max(s + minGap, Math.min(Math.round(endMs), dur));
  if (e - s < minGap) {
    s = Math.max(0, e - minGap);
  }
  return { startMs: s, endMs: e };
}

export type DropAction =
  | { kind: "none" }
  | { kind: "add-sounds"; audioPaths: string[]; skippedNonAudio: number }
  | { kind: "video-on-soundboard" }
  | { kind: "unsupported-audio" }
  | { kind: "open-video"; path: string }
  | { kind: "audio-on-other-tab" }
  | { kind: "unsupported-video" };

export function classifyDropAction(
  paths: string[],
  activeTab: string,
): DropAction {
  if (!Array.isArray(paths) || paths.length === 0) {
    return { kind: "none" };
  }

  const videoPath = paths.find(isVideoFilePath);

  const audioPaths = paths.filter(isAudioFilePath);

  if (activeTab === "soundboard") {
    if (audioPaths.length > 0) {
      return {
        kind: "add-sounds",
        audioPaths,
        skippedNonAudio: paths.length - audioPaths.length,
      };
    }
    if (videoPath) {
      return { kind: "video-on-soundboard" };
    }
    return { kind: "unsupported-audio" };
  }

  if (videoPath) {
    return { kind: "open-video", path: videoPath };
  }
  if (audioPaths.length === paths.length) {
    return { kind: "audio-on-other-tab" };
  }
  return { kind: "unsupported-video" };
}
