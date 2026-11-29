/**
 * Platform-aware UI helpers for macOS vs Windows formatting.
 */

import type { MacPermissionsStatus } from "./types";

export function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const platform = navigator.platform ?? "";
  const ua = navigator.userAgent ?? "";
  return /mac/i.test(platform) || /macintosh|mac os x/i.test(ua);
}

/**
 * Formats a stored shortcut accelerator string (e.g. "Alt+Shift+C", "Win+R")
 * for display on the current OS ("Option+Shift+C", "Cmd+R" on macOS).
 */
export function formatHotkeyLabel(
  accel: string,
  mac: boolean = isMacPlatform(),
): string {
  if (!accel) return accel;
  return accel
    .split("+")
    .map((raw) => {
      const part = raw.trim();
      const lower = part.toLowerCase();
      if (mac) {
        if (lower === "alt" || lower === "option") return "Option";
        if (
          lower === "win" ||
          lower === "super" ||
          lower === "meta" ||
          lower === "cmd" ||
          lower === "command"
        ) {
          return "Cmd";
        }
        return part;
      }
      if (lower === "option" || lower === "alt") return "Alt";
      if (
        lower === "cmd" ||
        lower === "command" ||
        lower === "super" ||
        lower === "meta" ||
        lower === "win"
      ) {
        return "Win";
      }
      return part;
    })
    .join("+");
}

/**
 * Normalizes a manual per-app audio target entry for the current OS.
 * Windows appends `.exe` when missing; macOS keeps bare app/process names.
 */
export function normalizeAppTargetInput(
  raw: string,
  mac: boolean = isMacPlatform(),
): string {
  const clean = raw.trim().toLowerCase();
  if (!clean) return "";
  if (mac) return clean;
  return clean.endsWith(".exe") ? clean : `${clean}.exe`;
}

/**
 * Default preview output directory shown outside Tauri (browser preview).
 */
export function defaultPreviewOutputDir(
  mac: boolean = isMacPlatform(),
): string {
  return mac ? "~/Movies/KAGE" : "C:\\Users\\You\\Videos\\KAGE";
}

/**
 * Returns true when running on macOS so UI chrome uses native traffic lights
 * rather than custom top-right Windows Minimize/Maximize/Close buttons.
 */
export function usesNativeMacWindowChrome(
  mac: boolean = isMacPlatform(),
): boolean {
  return mac;
}

/**
 * Stamps `data-platform="macos" | "windows"` onto `<html>` before React mounts
 * so platform typography and surface refinements apply with zero flash.
 */
export function applyPlatformDataset(
  doc: Document | undefined = typeof document !== "undefined" ? document : undefined,
  mac: boolean = isMacPlatform(),
): void {
  if (!doc?.documentElement) return;
  doc.documentElement.dataset.platform = mac ? "macos" : "windows";
}

/**
 * Returns true on macOS when Screen Recording TCC permission has been read and
 * is not granted yet so StudioView can show guided permission actions.
 */
export function needsScreenPermissionBanner(
  isMac: boolean,
  perms: MacPermissionsStatus | null,
): boolean {
  if (!isMac || !perms) return false;
  return perms.screenRecording !== "granted";
}
