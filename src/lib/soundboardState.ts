import type { AppSettings, SoundboardRuntime, VirtualMicStatus } from "./types";

export const SHIFT_ONLY_ERROR =
  "Add Alt, Ctrl or Win to this hotkey (Shift alone is used for walking in games).";

export const MISSING_MODIFIER_ERROR =
  "Add Alt, Ctrl or Win to this hotkey (for example, Alt+1).";

export const INVALID_HOTKEY_ERROR =
  "Press Alt, Ctrl or Win plus a key (for example, Alt+1).";

export const TOO_LONG_ERROR =
  "This sound is longer than 15 seconds. Trim it first, then add it again.";

export const MISSING_FILE_ERROR = "Sound file is missing. Add it again.";

export const UNSUPPORTED_FORMAT_ERROR = "Use a WAV, MP3, OGG or FLAC file.";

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

export function virtualMicStatusLabel(s: VirtualMicStatus): string {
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
      return "CABLE Input is set as your speakers";
    case "error":
      return "Error";
  }
}

export function extractFileName(filePath: string): string {
  const normalized = filePath.replace(/\\/g, "/");
  const idx = normalized.lastIndexOf("/");
  return idx >= 0 ? normalized.slice(idx + 1) : normalized;
}
