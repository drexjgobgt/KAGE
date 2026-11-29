import { describe, expect, it } from "vitest";
import {
  applyPlatformDataset,
  defaultPreviewOutputDir,
  formatHotkeyLabel,
  needsScreenPermissionBanner,
  normalizeAppTargetInput,
  usesNativeMacWindowChrome,
} from "./platform";

describe("formatHotkeyLabel", () => {
  it("formats Alt and Win modifiers as Option and Cmd on macOS", () => {
    expect(formatHotkeyLabel("Alt+C", true)).toBe("Option+C");
    expect(formatHotkeyLabel("Alt+Shift+C", true)).toBe("Option+Shift+C");
    expect(formatHotkeyLabel("Win+Shift+S", true)).toBe("Cmd+Shift+S");
    expect(formatHotkeyLabel("Cmd+R", true)).toBe("Cmd+R");
  });

  it("preserves Windows/non-macOS hotkey labels", () => {
    expect(formatHotkeyLabel("Alt+R", false)).toBe("Alt+R");
    expect(formatHotkeyLabel("Alt+Shift+C", false)).toBe("Alt+Shift+C");
    expect(formatHotkeyLabel("Option+C", false)).toBe("Alt+C");
    expect(formatHotkeyLabel("Cmd+R", false)).toBe("Win+R");
  });
});

describe("normalizeAppTargetInput", () => {
  it("does not append .exe on macOS", () => {
    expect(normalizeAppTargetInput("Discord", true)).toBe("discord");
    expect(normalizeAppTargetInput("  Spotify  ", true)).toBe("spotify");
    expect(normalizeAppTargetInput("   ", true)).toBe("");
  });

  it("appends .exe on Windows when missing", () => {
    expect(normalizeAppTargetInput("Discord", false)).toBe("discord.exe");
    expect(normalizeAppTargetInput("  VALORANT.EXE ", false)).toBe("valorant.exe");
    expect(normalizeAppTargetInput("   ", false)).toBe("");
  });
});

describe("defaultPreviewOutputDir", () => {
  it("returns platform-appropriate preview output directory", () => {
    expect(defaultPreviewOutputDir(true)).toBe("~/Movies/KAGE");
    expect(defaultPreviewOutputDir(false)).toBe("C:\\Users\\You\\Videos\\KAGE");
  });
});

describe("needsScreenPermissionBanner", () => {
  it("returns true on macOS when screenRecording is not-determined or denied", () => {
    expect(
      needsScreenPermissionBanner(true, {
        screenRecording: "not-determined",
        microphone: "granted",
      }),
    ).toBe(true);
    expect(
      needsScreenPermissionBanner(true, {
        screenRecording: "denied",
        microphone: "granted",
      }),
    ).toBe(true);
  });

  it("returns false on non-Mac, when null, or when screenRecording is granted", () => {
    expect(
      needsScreenPermissionBanner(false, {
        screenRecording: "not-determined",
        microphone: "not-determined",
      }),
    ).toBe(false);
    expect(needsScreenPermissionBanner(true, null)).toBe(false);
    expect(
      needsScreenPermissionBanner(true, {
        screenRecording: "granted",
        microphone: "denied",
      }),
    ).toBe(false);
  });
});

describe("usesNativeMacWindowChrome and applyPlatformDataset", () => {
  it("enables native overlay traffic-light chrome on macOS only", () => {
    expect(usesNativeMacWindowChrome(true)).toBe(true);
    expect(usesNativeMacWindowChrome(false)).toBe(false);
  });

  it("sets documentElement.dataset.platform cleanly", () => {
    const mockDoc = {
      documentElement: { dataset: {} as Record<string, string> },
    } as unknown as Document;

    applyPlatformDataset(mockDoc, true);
    expect(mockDoc.documentElement.dataset.platform).toBe("macos");

    applyPlatformDataset(mockDoc, false);
    expect(mockDoc.documentElement.dataset.platform).toBe("windows");

    expect(() => applyPlatformDataset(undefined, true)).not.toThrow();
  });
});
