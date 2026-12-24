import { isMacPlatform } from "./platform";

/** Soundboard wording that differs per OS. */
export interface SoundboardCopy {
  modifiers: string;
  modifiersShort: string;
  /** Voice apps named in general sentences. */
  voiceApps: string;
  /** "Play sounds to <listeners>". */
  listeners: string;
  /** Detected cable, for status lines. */
  cableName: string;
  /** Driver KAGE suggests when no cable is installed. */
  installName: string;
  installUrl: string;
  installHint: string;
  /** Microphone friends' apps must pick, as those apps list it. */
  discordDevice: string;
  gameTitle: string;
  gamePath: string;
  echoWarning: string;
  /** Where Virtual Mic audio goes. */
  sentTo: string;
  cableIsSpeakersLabel: string;
}

export function soundboardCopy(
  cableName: string | null = null,
  mac: boolean = isMacPlatform(),
): SoundboardCopy {
  if (mac) {
    const cable = cableName ?? "BlackHole 2ch";
    return {
      modifiers: "Option, Ctrl, or Cmd",
      modifiersShort: "Option/Ctrl/Cmd",
      voiceApps: "Discord and other voice apps",
      listeners: "Discord, other voice apps, and your headphones",
      cableName: cable,
      installName: "BlackHole 2ch",
      installUrl: "https://existential.audio/blackhole/",
      installHint:
        "Download and install the free driver, then restart your Mac if it is not detected. VB-Cable works too, with about 100 ms more delay.",
      discordDevice: cable,
      gameTitle: `Games and other voice apps: Microphone = "${cable}"`,
      gamePath: "Pick it in the app's voice or audio settings.",
      echoWarning:
        "Virtual Mic stopped to prevent echo. Set your Mac's sound output back to your headphones in System Settings > Sound.",
      sentTo: cable,
      cableIsSpeakersLabel: `${cable} is set as your speakers`,
    };
  }
  return {
    modifiers: "Alt, Ctrl, or Win",
    modifiersShort: "Alt/Ctrl/Win",
    voiceApps: "Discord and Valorant",
    listeners: "Discord, Valorant, and your headphones",
    cableName: "VB-Cable",
    installName: "VB-Cable",
    installUrl: "https://vb-audio.com/Cable/",
    installHint: "Download and install the free driver, then restart Windows if the installer asks.",
    discordDevice: "CABLE Output (VB-Audio Virtual Cable)",
    gameTitle: 'Valorant: Voice Chat Input Device = "CABLE Output"',
    gamePath: "Settings → Audio → Voice Chat → Input Device.",
    echoWarning:
      "Virtual Mic stopped to prevent echo. Set Windows default speakers back to your headphones.",
    sentTo: "CABLE Input",
    cableIsSpeakersLabel: "CABLE Input is set as your speakers",
  };
}
