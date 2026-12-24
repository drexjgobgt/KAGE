import { describe, expect, it } from "vitest";
import { DEFAULT_SETTINGS } from "./bridge";
import {
  detectIntegratedGpu,
  findHotkeyConflicts,
  formatCodecLabel,
  getEffectiveCaptureTargets,
  getIgpuRecommendation,
  getMicDenoisePresetPatch,
  getPendingRestartInfo,
  getSaveReplayDisabledReason,
  isEncodingOnCpu,
  normalizeCodec,
  resolveActiveConfigSource,
  resolveMicDenoisePreset,
} from "./configState";
import type { AppSettings, EngineStats, MonitorInfo } from "./types";

function makeStats(overrides: Partial<EngineStats> = {}): EngineStats {
  return {
    state: "buffering",
    encoder: {
      vendor: "nvenc",
      friendly_name: "NVIDIA NVENC",
      codec: "H.264",
      hardware: true,
      adapter_name: "NVIDIA GeForce RTX 4070",
      dedicated_vram_mb: 12288,
    },
    width: 1920,
    height: 1080,
    target_fps: 60,
    bitrate_kbps: 12_000,
    performance_mode: true,
    integrated_gpu: false,
    encoder_gpu: "auto",
    display_adapter: "NVIDIA GeForce RTX 4070",
    display_vram_mb: 12288,
    capture_fps: 60,
    buffer_seconds: 60,
    buffered_seconds: 25,
    ring_bytes: 20_000_000,
    ring_frames: 1500,
    process_rss_bytes: 40_000_000,
    encode_ms_avg: 1.2,
    gpu_submit_ms_avg: 0.3,
    dropped_frames: 0,
    device_resets: 0,
    audio_system: true,
    audio_mic: false,
    audio_drift_ms: 0.5,
    audio_error: null,
    mic_denoise_active: false,
    mic_input_db: -75,
    mic_vad_prob: 0,
    mic_gate_open: false,
    privacy_active: false,
    ring_enabled: true,
    uptime_seconds: 60,
    last_error: null,
    recording_active: false,
    recording_seconds: 0,
    recording_bytes: 0,
    recording_path: null,
    ...overrides,
  };
}

function makeSettings(overrides: Partial<AppSettings> = {}): AppSettings {
  return {
    ...DEFAULT_SETTINGS,
    ...overrides,
  };
}

describe("configState", () => {
  it("normalizes codec strings across engine and settings formats", () => {
    expect(normalizeCodec("H.264")).toBe("h264");
    expect(normalizeCodec("h264")).toBe("h264");
    expect(normalizeCodec("HEVC")).toBe("hevc");
    expect(normalizeCodec("H.265")).toBe("hevc");
    expect(formatCodecLabel("h264")).toBe("H.264");
    expect(formatCodecLabel("H.265")).toBe("HEVC");
  });

  it("resolves matching Default profile when settings match Default", () => {
    const res = resolveActiveConfigSource(makeSettings(), "default");
    expect(res.kind).toBe("profile");
    expect(res.profileId).toBe("default");
    expect(res.label).toBe("Profile: Default");
    expect(res.differsFromDefault).toBe(false);
  });

  it("resolves Custom Settings when global settings differ from Default profile", () => {
    const settings = makeSettings({ targetFps: 30, bitrateKbps: 10_000 });
    const res = resolveActiveConfigSource(settings, "default");
    expect(res.kind).toBe("custom");
    expect(res.profileId).toBeNull();
    expect(res.label).toBe("Custom Settings");
    expect(res.differsFromDefault).toBe(true);
  });

  it("resolves named profile when settings match a non-default profile", () => {
    const settings = makeSettings({
      bufferSeconds: 120,
      targetFps: 60,
      bitrateKbps: 25_000,
      codec: "hevc",
    });
    const res = resolveActiveConfigSource(settings, null);
    expect(res.kind).toBe("profile");
    expect(res.profileId).toBe("cine");
    expect(res.shortLabel).toBe("Cinema");
    expect(res.differsFromDefault).toBe(true);
  });

  it("does not trigger false restart required when engine codec is 'H.264' and settings codec is 'h264'", () => {
    const info = getPendingRestartInfo(makeSettings(), makeStats());
    expect(info.needsRestart).toBe(false);
    expect(info.reasons).toEqual([]);
  });

  it("asks for a restart when the encoder GPU choice changes", () => {
    const info = getPendingRestartInfo(makeSettings({ encoderGpu: "display" }), makeStats());
    expect(info.reasons).toEqual(["Encoder GPU"]);
  });

  it("reports CPU encoding only while the engine really encodes on the CPU", () => {
    const cpu = { ...makeStats().encoder, hardware: false };
    expect(isEncodingOnCpu(makeStats())).toBe(false);
    expect(isEncodingOnCpu(makeStats({ encoder: cpu }))).toBe(true);
    expect(isEncodingOnCpu(makeStats({ encoder: cpu, state: "idle" }))).toBe(false);
  });

  it("respects Game Mode caps when checking restart requirements on dGPU and iGPU", () => {
    // dGPU with Game Mode ON caps 120 fps -> 60 fps
    const dgpuSettings = makeSettings({ targetFps: 120, performanceMode: true });
    const dgpuStats = makeStats({ target_fps: 60, performance_mode: true, integrated_gpu: false });
    expect(getPendingRestartInfo(dgpuSettings, dgpuStats).needsRestart).toBe(false);

    // iGPU with Game Mode ON caps 60 fps / 12 Mbps -> 30 fps / 6 Mbps
    const igpuSettings = makeSettings({
      targetFps: 60,
      bitrateKbps: 12_000,
      performanceMode: true,
    });
    const igpuStats = makeStats({
      target_fps: 30,
      bitrate_kbps: 6_000,
      performance_mode: true,
      integrated_gpu: true,
    });
    expect(getPendingRestartInfo(igpuSettings, igpuStats).needsRestart).toBe(false);
  });

  it("reports exact pending restart reasons when profile codec and bitrate change", () => {
    const settings = makeSettings({ bitrateKbps: 25_000, codec: "hevc" });
    const stats = makeStats({ bitrate_kbps: 12_000 });
    const info = getPendingRestartInfo(settings, stats);
    expect(info.needsRestart).toBe(true);
    expect(info.reasons).toEqual(["Bitrate (12 to 25 Mbps)", "Codec (H.264 to HEVC)"]);
  });

  it("treats turning audio off as live but turning it on as needing a restart", () => {
    const off = makeSettings({ captureSystemAudio: false, captureMicrophone: false });
    const runningBoth = makeStats({ audio_system: true, audio_mic: true });
    expect(getPendingRestartInfo(off, runningBoth).needsRestart).toBe(false);

    const on = makeSettings({ captureSystemAudio: true, captureMicrophone: true });
    const runningNone = makeStats({ audio_system: false, audio_mic: false });
    expect(getPendingRestartInfo(on, runningNone).reasons).toEqual([
      "Game audio (On)",
      "Microphone (On)",
    ]);
  });

  it("returns no pending restart while engine is idle", () => {
    const settings = makeSettings({ bitrateKbps: 25_000, codec: "hevc" });
    const stats = makeStats({ state: "idle" });
    expect(getPendingRestartInfo(settings, stats).needsRestart).toBe(false);
  });

  it("recommends Game Mode when running on integrated GPU with Game Mode off", () => {
    const igpuStats = makeStats({
      integrated_gpu: true,
      performance_mode: false,
      encoder: {
        vendor: "intel-qsv",
        friendly_name: "Intel QSV",
        codec: "H.264",
        hardware: true,
        adapter_name: "NVIDIA GeForce RTX 4070",
        dedicated_vram_mb: 12288,
      },
      display_adapter: "Intel(R) Iris(R) Xe Graphics",
    });
    const rec = getIgpuRecommendation(igpuStats, makeSettings({ performanceMode: false }), []);
    expect(rec.show).toBe(true);
    expect(rec.adapterName).toBe("Intel(R) Iris(R) Xe Graphics");

    const recOffWhenEnabled = getIgpuRecommendation(
      igpuStats,
      makeSettings({ performanceMode: true }),
      [],
    );
    expect(recOffWhenEnabled.show).toBe(false);
  });

  it("detects integrated GPU from monitor adapter when engine is idle", () => {
    const monitors: MonitorInfo[] = [
      {
        index: 0,
        name: "\\\\.\\DISPLAY1",
        width: 1920,
        height: 1080,
        refresh_hz: 60,
        primary: true,
        adapter: "AMD Radeon(TM) Graphics",
      },
    ];
    const det = detectIntegratedGpu(
      makeStats({ state: "idle", integrated_gpu: false }),
      makeSettings({ monitorIndex: 0 }),
      monitors,
    );
    expect(det.integrated).toBe(true);
    expect(det.adapterName).toBe("AMD Radeon(TM) Graphics");
  });

  it("computes effective capture targets accurately", () => {
    expect(
      getEffectiveCaptureTargets({ targetFps: 120, bitrateKbps: 20_000, performanceMode: true }, true),
    ).toEqual({ targetFps: 30, bitrateKbps: 6_000, maxHeight: 720 });
    expect(
      getEffectiveCaptureTargets({ targetFps: 120, bitrateKbps: 20_000, performanceMode: true }, false),
    ).toEqual({ targetFps: 60, bitrateKbps: 20_000, maxHeight: 1080 });
    expect(
      getEffectiveCaptureTargets({ targetFps: 120, bitrateKbps: 20_000, performanceMode: false }, true),
    ).toEqual({ targetFps: 120, bitrateKbps: 20_000, maxHeight: 0 });
  });

  it("explains why Save Replay is disabled in every non-ready state", () => {
    expect(getSaveReplayDisabledReason(makeStats({ ring_enabled: false }), false)).toContain(
      "Replay Buffer is off",
    );
    expect(getSaveReplayDisabledReason(makeStats({ privacy_active: true }), false)).toContain(
      "Privacy Pause",
    );
    expect(getSaveReplayDisabledReason(makeStats({ buffered_seconds: 0.2 }), false)).toContain(
      "Recording initial footage",
    );
    expect(getSaveReplayDisabledReason(makeStats({ buffered_seconds: 12 }), false)).toBeNull();
  });

  it("detects duplicate hotkey conflicts and names the colliding action", () => {
    const clean = findHotkeyConflicts({
      hotkeySave: "Alt+C",
      hotkeyRecord: "Alt+R",
      hotkeyToggle: "Alt+Shift+C",
    });
    expect(clean).toEqual({ hotkeySave: null, hotkeyRecord: null, hotkeyToggle: null });

    const conflict = findHotkeyConflicts({
      hotkeySave: "Alt+C",
      hotkeyRecord: "alt+c",
      hotkeyToggle: "Alt+Shift+C",
    });
    expect(conflict.hotkeySave).toBe("Start / Stop Recording");
    expect(conflict.hotkeyRecord).toBe("Save Instant Replay");
    expect(conflict.hotkeyToggle).toBeNull();
  });

  it("resolves Krisp Studio preset for DEFAULT_SETTINGS and round-trips all named voice presets", () => {
    expect(resolveMicDenoisePreset(DEFAULT_SETTINGS)).toBe("krisp");

    for (const presetId of ["natural", "krisp", "esports"] as const) {
      const patch = getMicDenoisePresetPatch(presetId);
      const merged = makeSettings(patch);
      expect(resolveMicDenoisePreset(merged)).toBe(presetId);
    }

    expect(getMicDenoisePresetPatch("natural")).toEqual({
      micNoiseSuppression: true,
      micSuppressionStrength: 65,
      micVoiceGate: true,
      micGateAuto: true,
      micGateSensitivity: 35,
      micGateThresholdDb: -50,
      micGateHoldMs: 160,
      micHighpassFilter: true,
    });
    expect(getMicDenoisePresetPatch("esports")).toEqual({
      micNoiseSuppression: true,
      micSuppressionStrength: 100,
      micVoiceGate: true,
      micGateAuto: true,
      micGateSensitivity: 78,
      micGateThresholdDb: -38,
      micGateHoldMs: 90,
      micHighpassFilter: true,
    });
  });

  it("resolves Custom preset when any of the 8 mic denoise fields differs", () => {
    expect(resolveMicDenoisePreset(makeSettings({ micNoiseSuppression: false }))).toBe("custom");
    expect(resolveMicDenoisePreset(makeSettings({ micSuppressionStrength: 80 }))).toBe("custom");
    expect(resolveMicDenoisePreset(makeSettings({ micVoiceGate: false }))).toBe("custom");
    expect(resolveMicDenoisePreset(makeSettings({ micGateAuto: false }))).toBe("custom");
    expect(resolveMicDenoisePreset(makeSettings({ micGateSensitivity: 60 }))).toBe("custom");
    expect(resolveMicDenoisePreset(makeSettings({ micGateThresholdDb: -42 }))).toBe("custom");
    expect(resolveMicDenoisePreset(makeSettings({ micGateHoldMs: 200 }))).toBe("custom");
    expect(resolveMicDenoisePreset(makeSettings({ micHighpassFilter: false }))).toBe("custom");
  });

  it("never triggers pending engine restart when changing any of the 8 mic denoise fields", () => {
    const runningWithMic = makeStats({ audio_system: true, audio_mic: true });
    const modified = makeSettings({
      captureMicrophone: true,
      micNoiseSuppression: false,
      micSuppressionStrength: 40,
      micVoiceGate: false,
      micGateAuto: false,
      micGateSensitivity: 85,
      micGateThresholdDb: -30,
      micGateHoldMs: 260,
      micHighpassFilter: false,
    });
    const info = getPendingRestartInfo(modified, runningWithMic);
    expect(info.needsRestart).toBe(false);
    expect(info.reasons).toEqual([]);
  });
});
