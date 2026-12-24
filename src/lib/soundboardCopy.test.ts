import { describe, expect, it } from "vitest";
import { soundboardCopy } from "./soundboardCopy";

describe("soundboardCopy", () => {
  it("never mentions Windows-only names on macOS", () => {
    const text = Object.values(soundboardCopy(null, true)).join("\n");
    expect(text).not.toMatch(/Windows|Valorant|CABLE|\bAlt\b|\bWin\b/);
  });

  it("names the detected cable on macOS, and suggests BlackHole before one is found", () => {
    expect(soundboardCopy("BlackHole 2ch", true).discordDevice).toBe("BlackHole 2ch");
    expect(soundboardCopy("VB-Cable", true).discordDevice).toBe("VB-Cable");
    expect(soundboardCopy(null, true).discordDevice).toBe("BlackHole 2ch");
    expect(soundboardCopy(null, true).installUrl).toContain("existential.audio");
    expect(soundboardCopy(null, false).installUrl).toContain("vb-audio.com");
  });

  it("keeps the Windows device names", () => {
    const copy = soundboardCopy(null, false);
    expect(copy.discordDevice).toBe("CABLE Output (VB-Audio Virtual Cable)");
    expect(copy.sentTo).toBe("CABLE Input");
    expect(copy.modifiers).toBe("Alt, Ctrl, or Win");
  });
});
