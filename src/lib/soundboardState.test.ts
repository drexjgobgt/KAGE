import { describe, expect, it } from "vitest";
import { DEFAULT_SETTINGS } from "./bridge";
import {
  SHIFT_ONLY_ERROR,
  STOP_ALL_SLOT_ID,
  friendsCanHear,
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
    soundboardSlots: [
      {
        id: "slot-a",
        name: "Airhorn",
        file: "C:\\KAGE\\soundboard\\slot-a.wav",
        hotkey: "Alt+1",
        volume: 100,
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
