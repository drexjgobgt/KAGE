import { describe, expect, it } from "vitest";
import { DEFAULT_SETTINGS } from "./bridge";
import {
  SHIFT_ONLY_ERROR,
  STOP_ALL_SLOT_ID,
  clampTrimSelection,
  classifyDropAction,
  formatMsTimecode,
  formatSlotDuration,
  friendsCanHear,
  parseMsTimecode,
  setupSteps,
  soundboardConflict,
  validateSoundboardHotkey,
  virtualMicStatusLabel,
} from "./soundboardState";
import type { AppSettings, SoundboardRuntime } from "./types";

function makeRuntime(overrides: Partial<SoundboardRuntime> = {}): SoundboardRuntime {
  return {
    virtualMic: "off",
    virtualMicError: null,
    cable: {
      detected: false,
      deviceId: null,
      isDefaultOutput: false,
    },
    playing: 0,
    cacheBytes: 0,
    ...overrides,
  };
}

describe("validateSoundboardHotkey", () => {
  it("accepts Alt, Ctrl, and Win combinations", () => {
    expect(validateSoundboardHotkey("Alt+1")).toBeNull();
    expect(validateSoundboardHotkey("Ctrl+Shift+F5")).toBeNull();
    expect(validateSoundboardHotkey("Super+K")).toBeNull();
    expect(validateSoundboardHotkey("Win+2")).toBeNull();
  });

  it("rejects Shift-only hotkeys with the exact plain-language message", () => {
    expect(validateSoundboardHotkey("Shift+1")).toBe(SHIFT_ONLY_ERROR);
    expect(validateSoundboardHotkey("shift+F2")).toBe(SHIFT_ONLY_ERROR);
  });

  it("rejects bare keys and incomplete modifiers", () => {
    expect(validateSoundboardHotkey("1")).not.toBeNull();
    expect(validateSoundboardHotkey("Alt+")).not.toBeNull();
    expect(validateSoundboardHotkey("")).not.toBeNull();
    expect(validateSoundboardHotkey("Ctrl")).not.toBeNull();
  });
});

describe("soundboardConflict", () => {
  const baseSettings: AppSettings = {
    ...DEFAULT_SETTINGS,
    hotkeySave: "Alt+C",
    hotkeyToggle: "Alt+Shift+C",
    hotkeyRecord: "Alt+R",
    soundboardStopAllHotkey: "Alt+0",
    soundboardRepressStops: true,
    soundboardSlots: [
      {
        id: "slot-a",
        name: "Airhorn",
        file: "C:\\KAGE\\soundboard\\slot-a.wav",
        hotkey: "Alt+1",
        volume: 100,
        trimStartMs: 0,
        trimEndMs: null,
        durationMs: 2_500,
      },
    ],
  };

  it("detects conflicts with KAGE global hotkeys", () => {
    expect(soundboardConflict(baseSettings, "alt+c", null)).toBe("Save replay");
    expect(soundboardConflict(baseSettings, "Shift+Alt+C", null)).toBe("Arm/disarm buffer");
    expect(soundboardConflict(baseSettings, "Alt+R", null)).toBe("Start/stop recording");
  });

  it("detects conflict with another slot while skipping self", () => {
    expect(soundboardConflict(baseSettings, "Alt+1", null)).toBe("Airhorn");
    expect(soundboardConflict(baseSettings, "alt+1", "slot-b")).toBe("Airhorn");
    expect(soundboardConflict(baseSettings, "Alt+1", "slot-a")).toBeNull();
  });

  it("detects conflict with Stop all sounds while skipping self stop-all sentinel", () => {
    expect(soundboardConflict(baseSettings, "Alt+0", null)).toBe("Stop all sounds");
    expect(soundboardConflict(baseSettings, "alt+0", STOP_ALL_SLOT_ID)).toBeNull();
  });

  it("returns null when hotkey is free", () => {
    expect(soundboardConflict(baseSettings, "Alt+9", null)).toBeNull();
  });
});

describe("setupSteps & friendsCanHear", () => {
  it("marks setup complete only when cable is detected and Virtual Mic is running", () => {
    const offRt = makeRuntime({ cable: { detected: true, deviceId: "c1", isDefaultOutput: false }, virtualMic: "off" });
    expect(setupSteps({ virtualMicEnabled: false }, offRt)).toEqual({
      cable: true,
      virtualMicOn: false,
      complete: false,
    });

    const noCableRt = makeRuntime({ cable: { detected: false, deviceId: null, isDefaultOutput: false }, virtualMic: "running" });
    expect(setupSteps({ virtualMicEnabled: true }, noCableRt)).toEqual({
      cable: false,
      virtualMicOn: true,
      complete: false,
    });

    const readyRt = makeRuntime({ cable: { detected: true, deviceId: "c1", isDefaultOutput: false }, virtualMic: "running" });
    expect(setupSteps({ virtualMicEnabled: true }, readyRt)).toEqual({
      cable: true,
      virtualMicOn: true,
      complete: true,
    });
  });

  it("returns friendsCanHear false when Virtual Mic status is no-cable or off", () => {
    expect(
      friendsCanHear(
        { virtualMicEnabled: true },
        makeRuntime({ virtualMic: "no-cable" }),
      ),
    ).toBe(false);
    expect(
      friendsCanHear(
        { virtualMicEnabled: false },
        makeRuntime({ virtualMic: "running" }),
      ),
    ).toBe(false);
    expect(
      friendsCanHear(
        { virtualMicEnabled: true },
        makeRuntime({ virtualMic: "running" }),
      ),
    ).toBe(true);
  });
});

describe("virtualMicStatusLabel", () => {
  it("maps every VirtualMicStatus to the exact plain-language label", () => {
    expect(virtualMicStatusLabel("off")).toBe("Off");
    expect(virtualMicStatusLabel("starting")).toBe("Starting…");
    expect(virtualMicStatusLabel("running")).toBe("Running");
    expect(virtualMicStatusLabel("no-cable")).toBe("VB-Cable not found");
    expect(virtualMicStatusLabel("mic-missing")).toBe("Microphone not found");
    expect(virtualMicStatusLabel("cable-is-default-output")).toBe(
      "CABLE Input is set as your speakers",
    );
    expect(virtualMicStatusLabel("error")).toBe("Error");
  });
});

describe("trim timecode & duration formatting", () => {
  it("formats and parses mm:ss.mmm timecodes", () => {
    expect(formatMsTimecode(0)).toBe("00:00.000");
    expect(formatMsTimecode(3_250)).toBe("00:03.250");
    expect(formatMsTimecode(161_000)).toBe("02:41.000");
    expect(parseMsTimecode("00:03.250")).toBe(3_250);
    expect(parseMsTimecode("2:41")).toBe(161_000);
    expect(parseMsTimecode("12.5")).toBe(12_500);
    expect(parseMsTimecode("-1")).toBeNull();
    expect(parseMsTimecode("1:65")).toBeNull();
    expect(parseMsTimecode("abc")).toBeNull();
  });

  it("formats trimmed and untrimmed slot durations", () => {
    expect(
      formatSlotDuration({ trimStartMs: 1_000, trimEndMs: 4_200, durationMs: 161_000 }),
    ).toBe("0:03.2 / 2:41");
    expect(
      formatSlotDuration({ trimStartMs: 0, trimEndMs: null, durationMs: 161_000 }),
    ).toBe("2:41");
    expect(
      formatSlotDuration({ trimStartMs: 0, trimEndMs: null, durationMs: 3_200 }),
    ).toBe("0:03.2");
    expect(
      formatSlotDuration({ trimStartMs: 0, trimEndMs: null, durationMs: null }),
    ).toBeNull();
  });

  it("clamps trim selection with >50ms minimum span", () => {
    expect(clampTrimSelection(1_000, 1_020, 10_000)).toEqual({
      startMs: 1_000,
      endMs: 1_051,
    });
    expect(clampTrimSelection(0, 99_000, 10_000)).toEqual({
      startMs: 0,
      endMs: 10_000,
    });
    expect(clampTrimSelection(9_990, 10_000, 10_000)).toEqual({
      startMs: 9_949,
      endMs: 10_000,
    });
  });
});

describe("classifyDropAction", () => {
  it("routes audio drops to Soundboard when on the soundboard tab", () => {
    expect(
      classifyDropAction(["C:\\a.wav", "C:\\b.mp3"], "soundboard", true),
    ).toEqual({ kind: "add-sounds", audioPaths: ["C:\\a.wav", "C:\\b.mp3"], skippedNonAudio: 0 });
  });

  it("rejects video drops on the soundboard tab without opening trimmer", () => {
    expect(classifyDropAction(["C:\\clip.mp4"], "soundboard", true)).toEqual({
      kind: "video-on-soundboard",
    });
  });

  it("hints to open Soundboard when only audio files are dropped on other tabs", () => {
    expect(classifyDropAction(["C:\\boom.ogg"], "studio", true)).toEqual({
      kind: "audio-on-other-tab",
    });
    expect(classifyDropAction(["C:\\clip.mov"], "library", true)).toEqual({
      kind: "open-video",
      path: "C:\\clip.mov",
    });
  });

  it("preserves legacy video-only behavior when soundboard is unsupported (macOS)", () => {
    expect(classifyDropAction(["C:\\boom.wav"], "studio", false)).toEqual({
      kind: "unsupported-video",
    });
    expect(classifyDropAction(["C:\\clip.mp4"], "soundboard", false)).toEqual({
      kind: "open-video",
      path: "C:\\clip.mp4",
    });
  });
});
