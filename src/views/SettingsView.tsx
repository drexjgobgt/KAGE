import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { kage } from "../lib/bridge";
import {
  detectIntegratedGpu,
  findHotkeyConflicts,
  formatCodecLabel,
  getEffectiveCaptureTargets,
  getMicDenoisePresetPatch,
  HOTKEY_ACTION_LABELS,
  MIC_DENOISE_PRESET_LABELS,
  resolveMicDenoisePreset,
  type ActiveConfigSource,
  type HotkeyField,
  type IgpuRecommendation,
  type NamedMicDenoisePresetId,
  type PendingRestartInfo,
} from "../lib/configState";
import { formatBytes } from "../lib/format";
import {
  formatHotkeyLabel,
  isMacPlatform,
  needsScreenPermissionBanner,
  normalizeAppTargetInput,
} from "../lib/platform";
import type {
  AppSettings,
  AudioDevice,
  AudioIsolationMode,
  AudioSessionApp,
  EngineStats,
  MacPermissionsStatus,
  MicMeterSnapshot,
  MicTestMode,
  MonitorInfo,
  PowerState,
} from "../lib/types";
import { MacPermissionsBanner } from "./StudioView";
import {
  IconFolder,
  IconMic,
  IconMonitor,
  IconPlus,
  IconRefresh,
  IconVoiceWave,
} from "../components/Icons";
import { IgpuGameModeBanner, RestartEngineBanner } from "../components/StatusBanners";
import { ToggleSwitch } from "../components/ToggleSwitch";

interface SettingsViewProps {
  settings: AppSettings;
  stats: EngineStats;
  monitors: MonitorInfo[];
  audioDevices: AudioDevice[];
  powerNow: PowerState | null;
  diskFreeBytes: number | null;
  macPermissions: MacPermissionsStatus | null;
  permissionBusy: boolean;
  busy: boolean;
  ecoActive: boolean;
  configSource: ActiveConfigSource;
  pendingRestart: PendingRestartInfo;
  igpuRecommendation: IgpuRecommendation;
  onPatchSettings: (patch: Partial<AppSettings>) => void;
  onRestartEngine: () => void;
  onEnableGameMode: () => void;
  onChooseOutputFolder: () => void;
  onOpenOutputFolder: () => void;
  onCleanupNow: () => void;
  onRequestPermission: (kind: "screen" | "microphone") => void;
  onOpenPrivacySettings: (kind: "screen" | "microphone") => void;
  onRefreshPermissions: () => void;
}

type KeyCaptureResult =
  | { kind: "combo"; value: string }
  | { kind: "missing-modifier" }
  | { kind: "modifier-only" };

function parseKeyEvent(e: React.KeyboardEvent): KeyCaptureResult {
  if (["Control", "Alt", "Shift", "Meta"].includes(e.key)) {
    return { kind: "modifier-only" };
  }
  const mods: string[] = [];
  if (e.ctrlKey) mods.push("Ctrl");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  if (e.metaKey) mods.push("Win");
  if (mods.length === 0) {
    return { kind: "missing-modifier" };
  }

  let main: string;
  if (/^Key[A-Z]$/.test(e.code)) {
    main = e.code.slice(3);
  } else if (/^Digit[0-9]$/.test(e.code)) {
    main = e.code.slice(5);
  } else if (e.code === "Space") {
    main = "Space";
  } else if (/^F\d{1,2}$/.test(e.code)) {
    main = e.code;
  } else {
    main = e.key.length === 1 ? e.key.toUpperCase() : e.key;
  }
  return { kind: "combo", value: [...mods, main].join("+") };
}

function ToggleRow({
  label,
  hint,
  badge,
  checked,
  onChange,
}: {
  label: string;
  hint: string;
  badge?: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-4 py-3">
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs font-medium text-[#F3ECE4]">{label}</span>
          {badge && (
            <span className="rounded-[5px] border border-[#F5B971]/45 bg-[#1B1610] px-1.5 py-0.5 font-mono text-[10px] font-semibold text-[#F5B971]">
              {badge}
            </span>
          )}
        </div>
        <div className="mt-0.5 text-[11px] leading-relaxed text-[#94897E]">{hint}</div>
      </div>
      <ToggleSwitch checked={checked} onChange={onChange} ariaLabel={label} />
    </div>
  );
}

export function SettingsView({
  settings,
  stats,
  monitors,
  audioDevices,
  powerNow,
  diskFreeBytes,
  macPermissions,
  permissionBusy,
  busy,
  ecoActive,
  configSource,
  pendingRestart,
  igpuRecommendation,
  onPatchSettings,
  onRestartEngine,
  onEnableGameMode,
  onChooseOutputFolder,
  onOpenOutputFolder,
  onCleanupNow,
  onRequestPermission,
  onOpenPrivacySettings,
  onRefreshPermissions,
}: SettingsViewProps) {
  const [capturing, setCapturing] = useState<HotkeyField | null>(null);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [confirmCleanup, setConfirmCleanup] = useState(false);
  const [audioSessions, setAudioSessions] = useState<AudioSessionApp[]>([]);
  const [loadingSessions, setLoadingSessions] = useState(false);
  const [customAppExe, setCustomAppExe] = useState("");
  const [micMeter, setMicMeter] = useState<MicMeterSnapshot>({
    active: false,
    denoiseActive: false,
    inputDb: -75,
    outputDb: -75,
    vadProb: 0,
    gateOpen: false,
    testActive: false,
    testMode: "off",
    testError: null,
  });
  const [micTestMode, setMicTestMode] = useState<MicTestMode>("off");
  const [micTestBusy, setMicTestBusy] = useState(false);
  const [micTestError, setMicTestError] = useState<string | null>(null);
  const sessionsInFlightRef = useRef(false);
  const micMeterInFlightRef = useRef(false);
  const micTestModeRef = useRef<MicTestMode>("off");
  const micTestSeqRef = useRef(0);
  const mac = isMacPlatform();
  const micTestRunning = micTestMode !== "off";

  const applyMicTestMode = useCallback(async (nextMode: MicTestMode) => {
    const seq = ++micTestSeqRef.current;
    setMicTestBusy(true);
    setMicTestError(null);
    try {
      const snap = await kage.setMicTestMode(nextMode);
      if (seq !== micTestSeqRef.current) return;
      const resolvedMode: MicTestMode =
        snap.testMode ?? (snap.testActive ? nextMode : "off");
      micTestModeRef.current = resolvedMode;
      setMicTestMode(resolvedMode);
      setMicMeter(snap);
      if (snap.testError) {
        setMicTestError(snap.testError);
      }
    } catch (err) {
      if (seq !== micTestSeqRef.current) return;
      micTestModeRef.current = "off";
      setMicTestMode("off");
      setMicTestError(
        err instanceof Error
          ? err.message
          : "Could not start microphone loopback test.",
      );
    } finally {
      if (seq === micTestSeqRef.current) {
        setMicTestBusy(false);
      }
    }
  }, []);

  const handleToggleMicTest = () => {
    if (micTestMode !== "off") {
      void applyMicTestMode("off");
      return;
    }
    const allProcessingOff =
      !settings.micNoiseSuppression &&
      !settings.micVoiceGate &&
      !settings.micHighpassFilter;
    void applyMicTestMode(allProcessingOff ? "raw" : "processed");
  };

  const refreshAudioSessions = useCallback(async () => {
    if (sessionsInFlightRef.current) return;
    sessionsInFlightRef.current = true;
    setLoadingSessions(true);
    try {
      const list = await kage.getAudioSessions();
      setAudioSessions(list);
    } catch {
      /* ignore */
    } finally {
      sessionsInFlightRef.current = false;
      setLoadingSessions(false);
    }
  }, []);

  useEffect(() => {
    if (!settings.audioAppIsolation) return;
    let timer: number | null = null;

    const stopPolling = () => {
      if (timer !== null) {
        window.clearInterval(timer);
        timer = null;
      }
    };

    const startPolling = () => {
      if (document.hidden) return;
      void refreshAudioSessions();
      if (timer === null) {
        timer = window.setInterval(() => {
          if (document.hidden) {
            stopPolling();
            return;
          }
          void refreshAudioSessions();
        }, 3000);
      }
    };

    const onVisibilityChange = () => {
      if (document.hidden) {
        stopPolling();
      } else {
        startPolling();
      }
    };

    startPolling();
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("focus", startPolling);
    let disposed = false;
    let unlistenHidden: (() => void) | null = null;
    void kage.onDeckHidden(stopPolling).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlistenHidden = fn;
      }
    });

    return () => {
      disposed = true;
      stopPolling();
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("focus", startPolling);
      unlistenHidden?.();
    };
  }, [settings.audioAppIsolation, refreshAudioSessions]);

  useEffect(() => {
    if (mac) return;

    const stopIfTesting = () => {
      if (micTestModeRef.current === "off") return;
      micTestSeqRef.current += 1;
      micTestModeRef.current = "off";
      setMicTestMode("off");
      void kage.setMicTestMode("off").catch(() => {});
    };

    const onVisibilityChange = () => {
      if (document.hidden) {
        stopIfTesting();
      }
    };

    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("pagehide", stopIfTesting);

    let disposed = false;
    let unlistenHidden: (() => void) | null = null;
    void kage.onDeckHidden(stopIfTesting).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlistenHidden = fn;
      }
    });

    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("pagehide", stopIfTesting);
      unlistenHidden?.();
      stopIfTesting();
    };
  }, [mac]);

  useEffect(() => {
    const canPollMic =
      !mac &&
      ((settings.captureMicrophone && stats.state !== "idle" && stats.audio_mic) ||
        micTestRunning);

    if (!canPollMic) {
      setMicMeter((prev) => ({
        active: false,
        denoiseActive: false,
        inputDb: -75,
        outputDb: -75,
        vadProb: 0,
        gateOpen: false,
        testActive: false,
        testMode: "off",
        testError: prev.testError ?? null,
      }));
      return;
    }

    let disposed = false;
    let timer: number | null = null;
    let unlistenHidden: (() => void) | null = null;

    const pollOnce = async () => {
      if (disposed || document.hidden || micMeterInFlightRef.current) return;
      const pollSeq = micTestSeqRef.current;
      micMeterInFlightRef.current = true;
      try {
        const snap = await kage.getMicMeter();
        if (disposed || pollSeq !== micTestSeqRef.current) return;
        setMicMeter(snap);
        const syncedMode: MicTestMode = snap.testMode ?? "off";
        if (syncedMode !== micTestModeRef.current) {
          micTestModeRef.current = syncedMode;
          setMicTestMode(syncedMode);
        }
        if (snap.testError) {
          setMicTestError(snap.testError);
        }
      } catch {
        /* ignore transient IPC errors */
      } finally {
        micMeterInFlightRef.current = false;
      }
    };

    const stopPolling = () => {
      if (timer !== null) {
        window.clearInterval(timer);
        timer = null;
      }
    };

    const startPolling = () => {
      if (disposed || document.hidden) return;
      void pollOnce();
      if (timer === null) {
        timer = window.setInterval(() => {
          if (document.hidden) {
            stopPolling();
            return;
          }
          void pollOnce();
        }, 110);
      }
    };

    const onVisibilityChange = () => {
      if (document.hidden) {
        stopPolling();
      } else {
        startPolling();
      }
    };

    startPolling();
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("focus", startPolling);
    void kage.onDeckHidden(stopPolling).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlistenHidden = fn;
      }
    });

    return () => {
      disposed = true;
      stopPolling();
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("focus", startPolling);
      unlistenHidden?.();
    };
  }, [mac, settings.captureMicrophone, stats.state, stats.audio_mic, micTestRunning]);

  useEffect(() => {
    if (settings.autoCleanupDays <= 0) setConfirmCleanup(false);
  }, [settings.autoCleanupDays]);

  const normalizedTargets = settings.audioAppTargets.map((t) => t.toLowerCase());

  const toggleAudioAppTarget = (exe: string) => {
    const clean = exe.trim().toLowerCase();
    if (!clean) return;
    const exists = normalizedTargets.includes(clean);
    const next = exists
      ? normalizedTargets.filter((t) => t !== clean)
      : [...normalizedTargets, clean];
    onPatchSettings({ audioAppTargets: next });
  };

  const addCustomAudioApp = () => {
    const exe = normalizeAppTargetInput(customAppExe, mac);
    if (!exe) return;
    if (!normalizedTargets.includes(exe)) {
      onPatchSettings({ audioAppTargets: [...normalizedTargets, exe] });
    }
    setCustomAppExe("");
  };

  const offlineSavedTargets = normalizedTargets.filter(
    (t) => !audioSessions.some((s) => s.exe.toLowerCase() === t),
  );

  const gpuInfo = detectIntegratedGpu(stats, settings, monitors);
  const effectiveTargets = getEffectiveCaptureTargets(settings, gpuInfo.integrated);
  const hotkeyConflicts = findHotkeyConflicts(settings);
  const hasStoredConflict = Object.values(hotkeyConflicts).some(Boolean);

  const engineRunning = stats.state !== "idle";
  const micPreset = resolveMicDenoisePreset(settings);
  const micMeterLive =
    !mac &&
    micMeter.active &&
    (micTestRunning || (settings.captureMicrophone && engineRunning && stats.audio_mic));
  const micDbClamped = Math.max(-70, Math.min(0, micMeterLive ? micMeter.inputDb : -70));
  const micOutputDbClamped = Math.max(-70, Math.min(0, micMeterLive ? micMeter.outputDb : -70));
  const micLevelPct = ((micDbClamped + 70) / 70) * 100;
  const micOutputLevelPct = ((micOutputDbClamped + 70) / 70) * 100;
  const micOutputMuted =
    micMeterLive &&
    micTestMode !== "raw" &&
    (!micMeter.gateOpen || micMeter.outputDb <= -72);
  const activeMicTestError = micTestError || micMeter.testError || null;
  const manualThresholdPct = Math.max(
    0,
    Math.min(100, ((settings.micGateThresholdDb + 70) / 70) * 100),
  );
  const neuralVadModelActive =
    settings.micNoiseSuppression || (settings.micVoiceGate && settings.micGateAuto);
  const micVadPct = Math.round(Math.max(0, Math.min(1, micMeter.vadProb)) * 100);
  const liveSummary = engineRunning
    ? `${stats.buffer_seconds}s Replay Buffer · ${stats.width > 0 ? `${stats.width}x${stats.height} · ` : ""}${stats.target_fps} fps · ${(stats.bitrate_kbps / 1000).toFixed(0)} Mbps · ${formatCodecLabel(stats.encoder.codec)}`
    : null;

  const assignHotkey = (field: HotkeyField, combo: string) => {
    const others: HotkeyField[] = (["hotkeySave", "hotkeyRecord", "hotkeyToggle"] as const).filter(
      (f) => f !== field,
    );
    const conflict = others.find(
      (f) => settings[f].trim().toLowerCase() === combo.trim().toLowerCase(),
    );
    if (conflict) {
      setHotkeyError(
        `"${formatHotkeyLabel(combo, mac)}" is already assigned to ${HOTKEY_ACTION_LABELS[conflict]}. Choose a different shortcut.`,
      );
      setCapturing(null);
      return;
    }
    setHotkeyError(null);
    setCapturing(null);
    onPatchSettings({ [field]: combo });
  };

  const resetDefaultHotkeys = () => {
    setHotkeyError(null);
    setCapturing(null);
    onPatchSettings({
      hotkeySave: "Alt+C",
      hotkeyRecord: "Alt+R",
      hotkeyToggle: "Alt+Shift+C",
    });
  };

  return (
    <div className="flex flex-col gap-5 p-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <div className="flex flex-wrap items-center gap-2.5">
            <h1 className="font-display text-4xl leading-none text-[#F3ECE4]">
              Settings
            </h1>
            <span className="rounded-[5px] border border-[#E6C29F]/45 bg-[#241D15] px-2 py-0.5 font-mono text-[11px] font-medium text-[#E6C29F]">
              Active Config: {configSource.label}
            </span>
          </div>
          <p className="mt-1.5 text-xs text-[#B5AA9F]">
            {liveSummary
              ? `Live right now: ${liveSummary}. Editing capture settings below switches from a profile to Custom Settings.`
              : "Hotkeys, video quality, audio routing, storage, and background behavior."}
          </p>
        </div>
      </div>

      {(needsScreenPermissionBanner(mac, macPermissions) ||
        (mac &&
          macPermissions !== null &&
          settings.captureMicrophone &&
          macPermissions.microphone !== "granted")) &&
        macPermissions && (
          <MacPermissionsBanner
            perms={macPermissions}
            captureMicrophone={settings.captureMicrophone}
            permissionBusy={permissionBusy}
            onRequestPermission={onRequestPermission}
            onOpenPrivacySettings={onOpenPrivacySettings}
            onRefreshPermissions={onRefreshPermissions}
          />
        )}

      <IgpuGameModeBanner
        recommendation={igpuRecommendation}
        busy={busy}
        onEnableGameMode={onEnableGameMode}
      />

      <RestartEngineBanner
        pendingRestart={pendingRestart}
        liveSummary={liveSummary ?? undefined}
        busy={busy}
        onRestartEngine={onRestartEngine}
      />

      {/* Global Shortcuts */}
      <section aria-label="Global Hotkeys" className="bezel-outer">
        <div className="bezel-inner flex flex-col gap-3 p-5">
          <div className="flex flex-wrap items-start justify-between gap-2">
            <div>
              <h2 className="font-display text-2xl text-[#F3ECE4]">Global Shortcuts</h2>
              <p className="text-xs text-[#94897E]">
                Click any shortcut, then press a modifier (Alt, Ctrl, or Shift) plus a key (e.g. {formatHotkeyLabel("Alt+R", mac)}). Press Esc to cancel.
              </p>
            </div>
            <button
              type="button"
              onClick={resetDefaultHotkeys}
              title="Restore default shortcuts (Alt+C, Alt+R, Alt+Shift+C)"
              className="rounded-[8px] border border-[#6E655E] bg-[#1A1715] px-3 py-1.5 text-xs font-medium text-[#B5AA9F] hover:border-[#E6C29F] hover:text-[#F3ECE4]"
            >
              Reset Defaults
            </button>
          </div>

          {(hotkeyError || hasStoredConflict) && (
            <div
              role="alert"
              className="rounded-[8px] border border-[#FF6B6F]/50 bg-[#241112] px-3 py-2 text-xs text-[#FF6B6F]"
            >
              {hotkeyError ??
                "Two shortcuts use the same key combination. Reassign one below or click Reset Defaults."}
            </div>
          )}

          <div className="grid gap-3 md:grid-cols-3">
            {(
              [
                {
                  field: "hotkeySave",
                  title: "Save Instant Replay",
                  desc: `Save the last ${settings.bufferSeconds}s as an MP4 clip`,
                },
                {
                  field: "hotkeyRecord",
                  title: "Start / Stop Recording",
                  desc: "Record continuously straight to an MP4 file",
                },
                {
                  field: "hotkeyToggle",
                  title: "Turn Replay Buffer On / Off",
                  desc: "Start or stop background replay memory",
                },
              ] as const
            ).map(({ field, title, desc }) => {
              const active = capturing === field;
              const conflictWith = hotkeyConflicts[field];
              return (
                <div
                  key={field}
                  className={`flex flex-col justify-between gap-2 rounded-[10px] border bg-[#0D0B0A] p-3 ${
                    conflictWith ? "border-[#FF6B6F]/60" : "border-[#282320]"
                  }`}
                >
                  <div>
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-xs font-medium text-[#F3ECE4]">{title}</span>
                      {conflictWith && (
                        <span className="rounded bg-[#241112] border border-[#FF6B6F]/50 px-1.5 py-0.5 font-mono text-[9px] font-semibold text-[#FF6B6F]">
                          CONFLICT
                        </span>
                      )}
                    </div>
                    <div className="text-[11px] text-[#94897E]">{desc}</div>
                    {conflictWith && (
                      <div className="mt-1 text-[11px] text-[#FF6B6F]">
                        Conflicts with {conflictWith}
                      </div>
                    )}
                  </div>
                  <button
                    type="button"
                    onClick={() => {
                      setHotkeyError(null);
                      setCapturing(active ? null : field);
                    }}
                    onKeyDown={(e) => {
                      if (!active) return;
                      e.preventDefault();
                      e.stopPropagation();
                      if (e.key === "Escape") {
                        setCapturing(null);
                        setHotkeyError(null);
                        return;
                      }
                      const parsed = parseKeyEvent(e);
                      if (parsed.kind === "modifier-only") return;
                      if (parsed.kind === "missing-modifier") {
                        setHotkeyError(
                          `Include at least one modifier key (${mac ? "Option, Cmd, Ctrl, or Shift" : "Alt, Ctrl, or Shift"}), e.g. ${formatHotkeyLabel("Alt+C", mac)}.`,
                        );
                        return;
                      }
                      assignHotkey(field, parsed.value);
                    }}
                    className={`rounded-[8px] border px-3 py-1.5 font-mono text-xs font-semibold transition-colors ${
                      active
                        ? "border-[#E6C29F] bg-[#241D15] text-[#E6C29F]"
                        : conflictWith
                          ? "border-[#FF6B6F]/70 bg-[#241112] text-[#FF6B6F]"
                          : "border-[#6E655E] bg-[#1A1715] text-[#F3ECE4] hover:border-[#E6C29F]"
                    }`}
                  >
                    {active
                      ? "Press modifier + key (Esc to cancel)"
                      : formatHotkeyLabel(settings[field], mac)}
                  </button>
                </div>
              );
            })}
          </div>
        </div>
      </section>

      {/* Capture & Video */}
      <section aria-label="Capture and Video" className="bezel-outer">
        <div className="bezel-inner flex flex-col gap-4 p-5">
          <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h2 className="font-display text-2xl text-[#F3ECE4]">
              Capture and Video Quality
            </h2>
            <span className="text-[11px] text-[#94897E]">
              Replay Buffer length updates live; FPS, bitrate, codec, and Game Mode apply after restarting.
            </span>
          </div>

          <div className="grid gap-4 md:grid-cols-2">
            <label className="flex flex-col gap-1.5 text-xs">
              <div className="flex justify-between">
                <span className="font-medium text-[#F3ECE4]">Replay Buffer Length</span>
                <span className="font-mono tabular-nums text-[#E6C29F]">
                  {settings.bufferSeconds}s (live)
                </span>
              </div>
              <input
                type="range"
                min={15}
                max={300}
                step={15}
                value={settings.bufferSeconds}
                style={{
                  "--range-pct": `${Math.min(100, Math.max(0, ((settings.bufferSeconds - 15) / (300 - 15)) * 100))}%`,
                } as CSSProperties}
                onChange={(e) =>
                  onPatchSettings({ bufferSeconds: Number(e.target.value) })
                }
                className="kage-range w-full"
              />
            </label>

            <label className="flex flex-col gap-1.5 text-xs">
              <div className="flex justify-between">
                <span className="font-medium text-[#F3ECE4]">Target Bitrate</span>
                <span className="font-mono tabular-nums text-[#E6C29F]">
                  {(settings.bitrateKbps / 1000).toFixed(0)} Mbps
                  {effectiveTargets.bitrateKbps < settings.bitrateKbps && (
                    <span className="ml-1 text-[#F5B971]">
                      (capped to {(effectiveTargets.bitrateKbps / 1000).toFixed(0)} Mbps by Game Mode)
                    </span>
                  )}
                </span>
              </div>
              <input
                type="range"
                min={6000}
                max={60000}
                step={2000}
                value={settings.bitrateKbps}
                style={{
                  "--range-pct": `${Math.min(100, Math.max(0, ((settings.bitrateKbps - 6000) / (60000 - 6000)) * 100))}%`,
                } as CSSProperties}
                onChange={(e) =>
                  onPatchSettings({ bitrateKbps: Number(e.target.value) })
                }
                className="kage-range w-full"
              />
            </label>

            <div className="flex flex-col gap-1.5 text-xs">
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium text-[#F3ECE4]">Frame Rate</span>
                {effectiveTargets.targetFps < settings.targetFps && (
                  <span className="font-mono text-[11px] text-[#F5B971]">
                    Capped to {effectiveTargets.targetFps} fps by Game Mode
                  </span>
                )}
              </div>
              <div
                role="group"
                aria-label="Target frame rate"
                className="grid h-[38px] grid-cols-3 gap-1.5 rounded-[10px] border border-[#6E655E] bg-[#0A0908] p-1"
              >
                {[
                  { fps: 30, hint: "Light" },
                  { fps: 60, hint: "Balanced" },
                  { fps: 120, hint: "High Hz" },
                ].map(({ fps, hint }) => {
                  const selected = settings.targetFps === fps;
                  return (
                    <button
                      key={fps}
                      type="button"
                      aria-pressed={selected}
                      onClick={() => onPatchSettings({ targetFps: fps })}
                      className={`rounded-[7px] px-2 text-center font-mono text-xs transition-colors ${
                        selected
                          ? "border border-[#E6C29F] bg-[#241D15] font-semibold text-[#E6C29F]"
                          : "border border-transparent text-[#B5AA9F] hover:bg-[#141210] hover:text-[#F3ECE4]"
                      }`}
                    >
                      <span>{fps} FPS</span>
                      <span className="ml-1 hidden xl:inline text-[10px] text-[#94897E]">
                        ({hint})
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>

            <label className="flex flex-col gap-1.5 text-xs">
              <span className="font-medium text-[#F3ECE4]">Video Codec</span>
              <select
                value={settings.codec}
                onChange={(e) =>
                  onPatchSettings({ codec: e.target.value as "h264" | "hevc" })
                }
                className="h-[38px] rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-3 text-xs text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
              >
                <option value="h264">H.264 (Best Discord and video editor compatibility)</option>
                <option value="hevc">HEVC / H.265 (Smaller MP4 file size)</option>
              </select>
            </label>
          </div>

          <div className="grid gap-3 pt-1">
            <label className="flex flex-col gap-1.5 text-xs">
              <span className="inline-flex items-center gap-1.5 font-medium text-[#F3ECE4]">
                <IconMonitor className="h-3.5 w-3.5 text-[#E6C29F]" />
                Display Monitor
              </span>
              <select
                value={settings.monitorIndex}
                onChange={(e) =>
                  onPatchSettings({ monitorIndex: Number(e.target.value) })
                }
                className="h-[38px] rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-3 text-xs text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
              >
                {monitors.map((m) => (
                  <option key={m.index} value={m.index}>
                    {m.name} ({m.width}x{m.height}
                    {m.refresh_hz > 0 ? ` ${m.refresh_hz}Hz` : ""}
                    {m.primary ? ", Primary" : ""})
                  </option>
                ))}
              </select>
            </label>

            <div className="divide-y divide-[#282320] border-t border-[#282320] pt-1">
              <ToggleRow
                label="Game Mode"
                badge={
                  settings.performanceMode && gpuInfo.integrated
                    ? "720p 30fps iGPU cap"
                    : settings.performanceMode
                      ? "1080p 60fps cap"
                      : undefined
                }
                hint={
                  gpuInfo.integrated
                    ? "Caps capture to 720p at 30 fps (6 Mbps) on your integrated GPU whenever Replay Buffer or Recording runs, reducing FPS drops in games."
                    : "Caps capture to 1080p at 60 fps (or 720p at 30 fps / 6 Mbps on integrated GPUs) whenever Replay Buffer or Recording runs, reducing FPS drops in games."
                }
                checked={settings.performanceMode}
                onChange={(v) => onPatchSettings({ performanceMode: v })}
              />
            </div>
          </div>
        </div>
      </section>

      {/* Audio & Storage */}
      <div className="grid gap-5 lg:grid-cols-2">
        <section aria-label="Audio Settings" className="bezel-outer">
          <div className="bezel-inner flex h-full flex-col gap-3 p-5">
            <h2 className="font-display text-2xl text-[#F3ECE4]">Audio Routing</h2>
            <div className="divide-y divide-[#282320]">
              <ToggleRow
                label="Capture Game & Desktop Audio"
                hint="Records sound from your games and desktop into saved clips."
                checked={settings.captureSystemAudio}
                onChange={(v) => onPatchSettings({ captureSystemAudio: v })}
              />
              <ToggleRow
                label="Per-App Audio Filter"
                hint={
                  mac
                    ? "Pick specific apps to record or mute in clips (macOS ScreenCaptureKit). Updates live without restarting."
                    : "Pick specific apps to record or mute in clips (Windows 10 21H2 / 11). Updates live without restarting."
                }
                checked={settings.audioAppIsolation}
                onChange={(v) => onPatchSettings({ audioAppIsolation: v })}
              />
              {settings.audioAppIsolation && (
                <div className="flex flex-col gap-2.5 py-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="inline-flex rounded-[8px] border border-[#6E655E] bg-[#0A0908] p-0.5 text-[11px]">
                      {(
                        [
                          { id: "include" as AudioIsolationMode, label: "Record Selected Only" },
                          { id: "exclude" as AudioIsolationMode, label: "Mute Selected" },
                        ] as const
                      ).map((opt) => (
                        <button
                          key={opt.id}
                          type="button"
                          aria-pressed={settings.audioAppMode === opt.id}
                          onClick={() => onPatchSettings({ audioAppMode: opt.id })}
                          className={`rounded-[6px] px-2.5 py-1 font-medium transition-colors ${
                            settings.audioAppMode === opt.id
                              ? "bg-[#E6C29F] text-[#0A0908]"
                              : "text-[#B5AA9F] hover:text-[#F3ECE4]"
                          }`}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                    <button
                      type="button"
                      disabled={loadingSessions}
                      onClick={() => void refreshAudioSessions()}
                      className="inline-flex items-center gap-1 rounded-[7px] border border-[#6E655E] bg-[#1A1715] px-2.5 py-1 text-[11px] text-[#F3ECE4] hover:border-[#E6C29F] disabled:opacity-50"
                    >
                      <IconRefresh className="h-3 w-3" />
                      <span>{loadingSessions ? "Scanning..." : "Refresh Apps"}</span>
                    </button>
                  </div>

                  <p className="text-[11px] text-[#94897E]">
                    {settings.audioAppMode === "include"
                      ? "Only checked apps are recorded. Unchecked apps (like Spotify or your browser) stay silent."
                      : "All desktop audio is recorded except the checked apps below."}
                  </p>

                  <div className="max-h-40 overflow-y-auto rounded-[8px] border border-[#282320] bg-[#0A0908] divide-y divide-[#1E1A18]">
                    {audioSessions.length === 0 ? (
                      <div className="px-3 py-3 text-[11px] text-[#94897E]">
                        {mac
                          ? "No active audio apps detected right now. Launch a game or app playing sound and click Refresh, or add its app name below."
                          : "No active audio apps detected right now. Launch a game or app playing sound and click Refresh, or add its .exe below."}
                      </div>
                    ) : (
                      audioSessions.map((app) => {
                        const checked = normalizedTargets.includes(app.exe.toLowerCase());
                        return (
                          <label
                            key={app.exe}
                            className="flex cursor-pointer items-center justify-between gap-2 px-3 py-2 text-xs hover:bg-[#151210]"
                          >
                            <div className="flex min-w-0 items-center gap-2">
                              <input
                                type="checkbox"
                                checked={checked}
                                onChange={() => toggleAudioAppTarget(app.exe)}
                                className="h-3.5 w-3.5 shrink-0 accent-[#E6C29F]"
                              />
                              <div className="min-w-0">
                                <div className="truncate font-medium text-[#F3ECE4]">
                                  {app.displayName}
                                </div>
                                <div className="truncate font-mono text-[10px] text-[#94897E]">
                                  {app.exe}
                                </div>
                              </div>
                            </div>
                            <span
                              className={`shrink-0 rounded-full px-2 py-0.5 font-mono text-[10px] ${
                                app.active
                                  ? "border border-[#4ADE80]/40 bg-[#101A14] text-[#4ADE80]"
                                  : app.hasAudioSession
                                    ? "border border-[#E6C29F]/40 bg-[#241D15] text-[#E6C29F]"
                                    : "border border-[#282320] bg-[#141110] text-[#94897E]"
                              }`}
                            >
                              {app.active
                                ? "Active"
                                : app.hasAudioSession
                                  ? "Audio"
                                  : "Open"}
                            </span>
                          </label>
                        );
                      })
                    )}
                  </div>

                  {offlineSavedTargets.length > 0 && (
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="text-[10px] uppercase tracking-[0.12em] text-[#94897E]">
                        Saved (not running):
                      </span>
                      {offlineSavedTargets.map((exe) => (
                        <button
                          key={exe}
                          type="button"
                          onClick={() => toggleAudioAppTarget(exe)}
                          title={`Remove ${exe}`}
                          className="inline-flex items-center gap-1 rounded-[6px] border border-[#6E655E] bg-[#1A1715] px-2 py-0.5 font-mono text-[10px] text-[#E6C29F] hover:border-[#C92A32] hover:text-[#FF6B6F]"
                        >
                          <span>{exe}</span>
                          <span aria-hidden="true">x</span>
                        </button>
                      ))}
                    </div>
                  )}

                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      addCustomAudioApp();
                    }}
                    className="flex items-center gap-1.5"
                  >
                    <input
                      type="text"
                      value={customAppExe}
                      onChange={(e) => setCustomAppExe(e.target.value)}
                      placeholder={
                        mac
                          ? "Add app manually (e.g. discord or valorant)"
                          : "Add app manually (e.g. valorant-win64-shipping.exe)"
                      }
                      aria-label={mac ? "Add audio target application" : "Add audio target executable"}
                      className="min-w-0 flex-1 rounded-[7px] border border-[#6E655E] bg-[#0A0908] px-2.5 py-1.5 font-mono text-[11px] text-[#F3ECE4] placeholder:text-[#94897E] focus:border-[#E6C29F] focus:outline-none"
                    />
                    <button
                      type="submit"
                      disabled={!customAppExe.trim()}
                      title={!customAppExe.trim() ? "Enter an app name first" : "Add app to audio list"}
                      className="inline-flex items-center gap-1 rounded-[7px] border border-[#6E655E] bg-[#1A1715] px-2.5 py-1.5 text-[11px] font-medium text-[#F3ECE4] hover:border-[#E6C29F] disabled:opacity-45"
                    >
                      <IconPlus className="h-3 w-3" />
                      <span>Add</span>
                    </button>
                  </form>
                </div>
              )}
              <ToggleRow
                label="Capture Microphone"
                hint="Records your selected microphone alongside game audio."
                checked={settings.captureMicrophone}
                onChange={(v) => onPatchSettings({ captureMicrophone: v })}
              />
              <ToggleRow
                label="Separate Audio Tracks (Game + Mic)"
                hint="Saves Game audio on Track 1 and Microphone on Track 2 in MP4 for editing. Fit-to-Size export merges both for Discord."
                checked={settings.separateAudioTracks}
                onChange={(v) => onPatchSettings({ separateAudioTracks: v })}
              />
            </div>

            <label className="mt-1 flex flex-col gap-1.5 text-xs">
              <span className="font-medium text-[#F3ECE4]">Microphone Input Device</span>
              <select
                value={settings.micDeviceId ?? ""}
                onChange={(e) =>
                  onPatchSettings({
                    micDeviceId: e.target.value ? e.target.value : null,
                  })
                }
                className="h-[38px] rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-3 text-xs text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
              >
                <option value="">
                  {mac ? "macOS Default Input Device" : "Windows Default Microphone"}
                </option>
                {audioDevices.map((d) => (
                  <option key={d.id} value={d.id}>
                    {d.name}{d.isDefault ? " (Default)" : ""}
                  </option>
                ))}
              </select>
              {mac && (
                <p className="text-[11px] leading-relaxed text-[#94897E]">
                  Bluetooth headset note: macOS switches Bluetooth headsets to low-bandwidth Hands-Free (HFP) mode when their built-in mic is active. Pick your MacBook built-in mic or a USB mic above to keep stereo game audio at full quality.
                </p>
              )}
              {mac && macPermissions && macPermissions.microphone !== "granted" && (
                <div className="mt-1 flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-[#282320] bg-[#0D0B0A] px-3 py-2 text-[11px]">
                  <span className="text-[#B5AA9F]">
                    Microphone permission: {macPermissions.microphone === "denied" ? "Denied in System Settings" : "Not granted yet"}
                  </span>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      disabled={permissionBusy}
                      onClick={() => onRequestPermission("microphone")}
                      className="rounded-[6px] border border-[#6E655E] bg-[#1A1715] px-2.5 py-1 text-[11px] font-medium text-[#E6C29F] hover:border-[#E6C29F] disabled:opacity-50"
                    >
                      Grant
                    </button>
                    <button
                      type="button"
                      disabled={permissionBusy}
                      onClick={() => onOpenPrivacySettings("microphone")}
                      className="rounded-[6px] border border-[#6E655E] bg-[#12100E] px-2.5 py-1 text-[11px] text-[#F3ECE4] hover:border-[#E6C29F] disabled:opacity-50"
                    >
                      Open System Settings
                    </button>
                  </div>
                </div>
              )}
            </label>

            {/* Voice Noise Suppression & Sensitivity Sub-panel */}
            <div
              aria-label="Voice Noise Suppression and Sensitivity"
              className="mt-2 flex flex-col gap-3 rounded-[10px] border border-[#282320] bg-[#0D0B0A] p-3.5"
            >
              {mac ? (
                <div className="flex items-start gap-2.5">
                  <IconVoiceWave className="mt-0.5 h-4 w-4 shrink-0 text-[#94897E]" />
                  <div>
                    <div className="text-xs font-medium text-[#F3ECE4]">
                      AI Noise Suppression &amp; Voice Sensitivity
                    </div>
                    <p className="mt-0.5 text-[11px] leading-relaxed text-[#94897E]">
                      Neural RNNoise suppression and the Voice Activity Gate run on the Windows WASAPI capture pipeline. macOS captures your selected microphone directly via ScreenCaptureKit.
                    </p>
                  </div>
                </div>
              ) : (
                <>
                  {/* Header: AI Noise Suppression Toggle + Status Badge */}
                  <div className="flex items-start justify-between gap-3">
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <IconVoiceWave className="h-3.5 w-3.5 shrink-0 text-[#E6C29F]" />
                        <span className="text-xs font-semibold text-[#F3ECE4]">
                          AI Noise Suppression (Krisp-style)
                        </span>
                        <span className="rounded-[5px] border border-[#E6C29F]/40 bg-[#241D15] px-1.5 py-0.5 font-mono text-[9px] font-semibold uppercase tracking-wider text-[#E6C29F]">
                          LIVE · ~0.1% CPU · OFFLINE
                        </span>
                        <span
                          className={`rounded-[5px] border px-1.5 py-0.5 font-mono text-[9px] font-semibold uppercase tracking-wider ${
                            micTestMode === "raw"
                              ? "border-[#F5B971]/50 bg-[#1B1610] text-[#F5B971]"
                              : micTestRunning
                                ? micMeterLive && !micMeter.gateOpen
                                  ? "border-[#F5B971]/45 bg-[#1B1610] text-[#F5B971]"
                                  : "border-[#4ADE80]/50 bg-[#101A14] text-[#4ADE80]"
                                : !settings.captureMicrophone
                                  ? "border-[#282320] bg-[#141210] text-[#94897E]"
                                  : micMeterLive
                                    ? micMeter.gateOpen
                                      ? "border-[#4ADE80]/45 bg-[#101A14] text-[#4ADE80]"
                                      : "border-[#F5B971]/40 bg-[#1B1610] text-[#F5B971]"
                                    : "border-[#282320] bg-[#141210] text-[#B5AA9F]"
                          }`}
                        >
                          {micTestMode === "raw"
                            ? "RAW TEST"
                            : micTestRunning
                              ? micMeterLive && !micMeter.gateOpen
                                ? "NOISE GATED"
                                : "TESTING LIVE"
                              : !settings.captureMicrophone
                                ? "MIC OFF"
                                : micMeterLive
                                  ? micMeter.gateOpen
                                    ? "VOICE ACTIVE"
                                    : "NOISE GATED"
                                  : "STANDBY"}
                        </span>
                      </div>
                      <p className="mt-1 text-[11px] leading-relaxed text-[#94897E]">
                        Neural RNNoise speech model removes keyboard clacks, mouse clicks, fan hum, and background noise offline with ~0.1% CPU.
                      </p>
                    </div>
                    <ToggleSwitch
                      checked={settings.micNoiseSuppression}
                      onChange={(v) => onPatchSettings({ micNoiseSuppression: v })}
                      ariaLabel="AI Noise Suppression (Krisp-style)"
                    />
                  </div>

                  {!settings.captureMicrophone && (
                    <div className="rounded-[8px] border border-[#282320] bg-[#12100E] px-3 py-2 text-[11px] text-[#B5AA9F]">
                      Turn on <span className="font-medium text-[#F3ECE4]">Capture Microphone</span> above to record your voice in clips — you can still use <span className="font-medium text-[#E6C29F]">Test Mic</span> below right now to compare Raw vs AI Denoised.
                    </div>
                  )}

                  {/* Quick Preset Pills */}
                  <div className="flex flex-col gap-1.5">
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-mono text-[10px] font-semibold uppercase tracking-[0.14em] text-[#94897E]">
                        Voice Preset
                      </span>
                      {micPreset === "custom" && (
                        <button
                          type="button"
                          onClick={() => onPatchSettings(getMicDenoisePresetPatch("krisp"))}
                          title="Reset voice settings back to Krisp Studio defaults"
                          className="font-mono text-[10px] font-medium text-[#E6C29F] hover:text-[#F0D2B4] underline-offset-2 hover:underline"
                        >
                          Reset to Krisp Studio
                        </button>
                      )}
                    </div>
                    <div
                      role="group"
                      aria-label="Voice noise suppression presets"
                      className="flex flex-wrap items-center gap-1.5 rounded-[9px] border border-[#282320] bg-[#0A0908] p-1"
                    >
                      {(
                        [
                          { id: "natural" as NamedMicDenoisePresetId, title: "Light cleanup (65% strength, 35% sensitivity)" },
                          { id: "krisp" as NamedMicDenoisePresetId, title: "Balanced Krisp Studio default (90% strength, 55% sensitivity)" },
                          { id: "esports" as NamedMicDenoisePresetId, title: "Maximum mechanical keyboard rejection (100% strength, 78% sensitivity)" },
                        ] as const
                      ).map(({ id, title }) => {
                        const selected = micPreset === id;
                        return (
                          <button
                            key={id}
                            type="button"
                            aria-pressed={selected}
                            title={title}
                            onClick={() => onPatchSettings(getMicDenoisePresetPatch(id))}
                            className={`flex-1 rounded-[6px] px-2.5 py-1.5 text-center text-[11px] font-medium transition-colors ${
                              selected
                                ? "bg-[#E6C29F] font-semibold text-[#0A0908]"
                                : "text-[#B5AA9F] hover:bg-[#151210] hover:text-[#F3ECE4]"
                            }`}
                          >
                            {MIC_DENOISE_PRESET_LABELS[id]}
                          </button>
                        );
                      })}
                      {micPreset === "custom" && (
                        <span
                          aria-label="Custom voice settings active"
                          className="rounded-[6px] border border-[#E6C29F]/45 bg-[#241D15] px-2.5 py-1.5 font-mono text-[10px] font-semibold text-[#E6C29F]"
                        >
                          Custom
                        </span>
                      )}
                    </div>
                  </div>

                  {/* Live Mic Loopback A/B Test Bar + Discord-Style Voice & Input Sensitivity Meter */}
                  <div className="flex flex-col gap-2.5 rounded-[8px] border border-[#282320] bg-[#0A0908] px-3 py-2.5">
                    {/* Mic Loopback Test Controls */}
                    <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[#1E1A18] pb-2.5">
                      <button
                        type="button"
                        disabled={micTestBusy}
                        aria-pressed={micTestRunning}
                        onClick={handleToggleMicTest}
                        title={
                          micTestRunning
                            ? "Stop live microphone loopback"
                            : "Hear your microphone live in your headphones to compare AI Denoised vs Raw Mic"
                        }
                        className={`inline-flex items-center gap-1.5 rounded-[7px] border px-2.5 py-1.5 text-[11px] font-semibold transition-colors disabled:opacity-55 ${
                          micTestRunning
                            ? "border-[#4ADE80]/55 bg-[#101A14] text-[#4ADE80] hover:border-[#4ADE80]"
                            : "border-[#E6C29F]/60 bg-[#241D15] text-[#E6C29F] hover:border-[#E6C29F] hover:bg-[#2C2319]"
                        }`}
                      >
                        {micTestRunning ? (
                          <span
                            aria-hidden="true"
                            className="h-2 w-2 rounded-full bg-[#4ADE80] animate-pulse"
                          />
                        ) : (
                          <IconMic className="h-3.5 w-3.5" />
                        )}
                        <span>{micTestRunning ? "Stop Test" : "Test Mic"}</span>
                      </button>

                      <div
                        role="group"
                        aria-label="Live microphone A/B audition mode"
                        className="inline-flex flex-wrap items-center gap-1 rounded-[7px] border border-[#282320] bg-[#12100E] p-0.5 text-[11px]"
                      >
                        <button
                          type="button"
                          disabled={micTestBusy}
                          aria-pressed={micTestMode === "processed"}
                          title="Hear your mic with current AI Noise Suppression, Voice Gate & Rumble Filter"
                          onClick={() => void applyMicTestMode("processed")}
                          className={`rounded-[5px] px-2.5 py-1 font-medium transition-colors disabled:opacity-55 ${
                            micTestMode === "processed"
                              ? "bg-[#E6C29F] font-semibold text-[#0A0908]"
                              : "text-[#B5AA9F] hover:bg-[#1A1715] hover:text-[#F3ECE4]"
                          }`}
                        >
                          AI Denoised (After)
                        </button>
                        <button
                          type="button"
                          disabled={micTestBusy}
                          aria-pressed={micTestMode === "raw"}
                          title="Hear unprocessed raw microphone input to compare background noise"
                          onClick={() => void applyMicTestMode("raw")}
                          className={`rounded-[5px] px-2.5 py-1 font-medium transition-colors disabled:opacity-55 ${
                            micTestMode === "raw"
                              ? "bg-[#2A2016] font-semibold text-[#F5B971] ring-1 ring-inset ring-[#F5B971]/60"
                              : "text-[#B5AA9F] hover:bg-[#1A1715] hover:text-[#F3ECE4]"
                          }`}
                        >
                          Raw Mic (Before)
                        </button>
                      </div>
                    </div>

                    {activeMicTestError && (
                      <div
                        role="alert"
                        className="rounded-[7px] border border-[#FF6B6F]/50 bg-[#241112] px-2.5 py-1.5 text-[11px] text-[#FF6B6F]"
                      >
                        {activeMicTestError}
                      </div>
                    )}

                    <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                      <div className="flex items-center gap-1.5">
                        <span className="font-medium text-[#F3ECE4]">
                          Live Input Level
                        </span>
                        {micTestMode === "raw" && (
                          <span className="rounded-[4px] border border-[#F5B971]/45 bg-[#1B1610] px-1.5 py-0.5 font-mono text-[9px] font-semibold uppercase tracking-wider text-[#F5B971]">
                            Raw Bypass
                          </span>
                        )}
                      </div>
                      <div className="flex flex-wrap items-center gap-2 font-mono tabular-nums text-[10px]">
                        {neuralVadModelActive && micTestMode !== "raw" && (
                          <span className="text-[#E6C29F]">
                            Neural VAD {micMeterLive ? `${micVadPct}%` : "--"}
                          </span>
                        )}
                        <span
                          className={
                            micTestMode === "raw"
                              ? "text-[#F5B971]"
                              : micOutputMuted
                                ? "text-[#94897E]"
                                : "text-[#B5AA9F]"
                          }
                        >
                          {!micMeterLive
                            ? "-- dB"
                            : micTestMode === "raw"
                              ? `In ${Math.round(micMeter.inputDb)} dB -> Out ${Math.round(micMeter.outputDb)} dB · Raw Bypass`
                              : micOutputMuted
                                ? `In ${Math.round(micMeter.inputDb)} dB -> Out Muted`
                                : `In ${Math.round(micMeter.inputDb)} dB · Out ${Math.round(micMeter.outputDb)} dB`}
                        </span>
                      </div>
                    </div>

                    <div
                      role="meter"
                      aria-label="Live microphone input and output level in decibels"
                      aria-valuemin={-70}
                      aria-valuemax={0}
                      aria-valuenow={Math.round(micDbClamped)}
                      className="relative h-3 w-full overflow-hidden rounded-full border border-[#282320] bg-[#161311]"
                    >
                      {/* Raw input layer (shows background noise floor before AI denoise/gate) */}
                      <div
                        aria-hidden="true"
                        className={`absolute inset-y-0 left-0 origin-left transition-[width,background-color] duration-100 ${
                          micMeterLive
                            ? micTestMode === "raw"
                              ? "bg-[#F5B971]/85"
                              : "bg-[#8A7158]/65"
                            : "bg-[#282320]"
                        }`}
                        style={{ width: `${micMeterLive ? Math.max(2, micLevelPct) : 0}%` }}
                      />
                      {/* Processed output layer (disappears when gated or attenuated) */}
                      {micMeterLive && micTestMode !== "raw" && (
                        <div
                          aria-hidden="true"
                          className={`absolute inset-y-0 left-0 origin-left transition-[width,opacity,background-color] duration-100 ${
                            micOutputMuted ? "bg-[#4ADE80] opacity-0" : "bg-[#4ADE80] opacity-100"
                          }`}
                          style={{
                            width: `${micOutputMuted ? 0 : Math.max(2, micOutputLevelPct)}%`,
                          }}
                        />
                      )}
                      {!settings.micGateAuto && settings.micVoiceGate && micTestMode !== "raw" && (
                        <div
                          aria-hidden="true"
                          title={`Manual gate threshold: ${settings.micGateThresholdDb} dB`}
                          className="pointer-events-none absolute inset-y-0 w-[2.5px] -translate-x-1/2 bg-[#E6C29F] shadow-[0_0_6px_rgba(230,194,159,0.7)]"
                          style={{ left: `${manualThresholdPct}%` }}
                        />
                      )}
                    </div>

                    <div className="flex items-center justify-between gap-2 font-mono text-[10px] tabular-nums text-[#94897E]">
                      <span>-70 dB</span>
                      <span className="truncate text-center">
                        {micTestMode === "raw"
                          ? "Raw Bypass — unprocessed room & keyboard noise audible"
                          : micTestMode === "processed"
                            ? !settings.micGateAuto && settings.micVoiceGate
                              ? `AI Denoised · Threshold ${settings.micGateThresholdDb} dB`
                              : settings.micVoiceGate
                                ? `AI Denoised · Auto Neural VAD (${settings.micGateSensitivity}%)`
                                : "AI Denoised · Voice gate bypassed"
                            : !settings.captureMicrophone
                              ? "Click Test Mic above to audition before enabling mic capture"
                              : !engineRunning
                                ? "Click Test Mic above or start Replay Buffer to preview live meter"
                                : !stats.audio_mic
                                  ? "Click Test Mic above or restart engine to activate mic input"
                                  : !settings.micGateAuto && settings.micVoiceGate
                                    ? `Threshold ${settings.micGateThresholdDb} dB`
                                    : settings.micVoiceGate
                                      ? `Auto Neural VAD · Sensitivity ${settings.micGateSensitivity}%`
                                      : "Voice gate bypassed"}
                      </span>
                      <span>0 dB</span>
                    </div>

                    {micTestRunning && (
                      <div className="flex items-center justify-between gap-2 rounded-[6px] border border-[#282320] bg-[#12100E] px-2.5 py-1.5 text-[10px] leading-snug text-[#94897E]">
                        <span>
                          Wear headphones to avoid speaker feedback. Loopback stops automatically after 60s or when leaving Settings.
                        </span>
                      </div>
                    )}
                  </div>

                  {/* Suppression Strength Slider */}
                  <label className="flex flex-col gap-1.5 text-xs">
                    <div className="flex items-center justify-between gap-2">
                      <span className={settings.micNoiseSuppression ? "font-medium text-[#F3ECE4]" : "font-medium text-[#94897E]"}>
                        Suppression Strength
                      </span>
                      <span className="font-mono tabular-nums text-[#E6C29F]">
                        {settings.micSuppressionStrength}%
                      </span>
                    </div>
                    <input
                      type="range"
                      min={0}
                      max={100}
                      step={1}
                      value={settings.micSuppressionStrength}
                      disabled={!settings.micNoiseSuppression}
                      title={
                        settings.micNoiseSuppression
                          ? `AI noise suppression wet mix: ${settings.micSuppressionStrength}%`
                          : "Turn on AI Noise Suppression above to adjust suppression strength"
                      }
                      style={{
                        "--range-pct": `${Math.min(100, Math.max(0, settings.micSuppressionStrength))}%`,
                      } as CSSProperties}
                      onChange={(e) =>
                        onPatchSettings({ micSuppressionStrength: Number(e.target.value) })
                      }
                      className="kage-range w-full"
                    />
                  </label>

                  {/* Voice Activity Gate & Auto Sensitivity */}
                  <div className="flex flex-col gap-2.5 border-t border-[#282320] pt-2.5">
                    <div className="flex items-center justify-between gap-3">
                      <div className="min-w-0 flex-1">
                        <div className="text-xs font-medium text-[#F3ECE4]">
                          Voice Activity Gate (Input Sensitivity)
                        </div>
                        <div className="mt-0.5 text-[11px] text-[#94897E]">
                          Mutes your microphone automatically between phrases so idle room noise stays silent.
                        </div>
                      </div>
                      <ToggleSwitch
                        checked={settings.micVoiceGate}
                        onChange={(v) => onPatchSettings({ micVoiceGate: v })}
                        ariaLabel="Voice Activity Gate (Input Sensitivity)"
                      />
                    </div>

                    <div className="flex items-center justify-between gap-3">
                      <div className="min-w-0 flex-1">
                        <div className={settings.micVoiceGate ? "text-xs font-medium text-[#F3ECE4]" : "text-xs font-medium text-[#94897E]"}>
                          Auto Sensitivity (Neural VAD)
                        </div>
                        <div className="mt-0.5 text-[11px] text-[#94897E]">
                          {settings.micGateAuto
                            ? "Opens the mic only when speech is detected instead of reacting to loud clicks."
                            : "Manual decibel mode — opens whenever input crosses the brass threshold marker above."}
                        </div>
                      </div>
                      <ToggleSwitch
                        checked={settings.micGateAuto}
                        disabled={!settings.micVoiceGate}
                        title={
                          settings.micVoiceGate
                            ? "Switch between Neural VAD auto sensitivity and manual dB threshold"
                            : "Turn on Voice Activity Gate above first"
                        }
                        onChange={(v) => onPatchSettings({ micGateAuto: v })}
                        ariaLabel="Auto Sensitivity (Neural VAD)"
                      />
                    </div>

                    {settings.micGateAuto ? (
                      <label className="flex flex-col gap-1.5 text-xs">
                        <div className="flex items-center justify-between gap-2">
                          <span className={settings.micVoiceGate ? "font-medium text-[#F3ECE4]" : "font-medium text-[#94897E]"}>
                            AI Voice Sensitivity
                          </span>
                          <span className="font-mono tabular-nums text-[#E6C29F]">
                            {settings.micGateSensitivity}%{" "}
                            <span className="text-[#94897E]">
                              ({settings.micGateSensitivity <= 35 ? "Lenient" : settings.micGateSensitivity >= 70 ? "Strict" : "Balanced"})
                            </span>
                          </span>
                        </div>
                        <input
                          type="range"
                          min={0}
                          max={100}
                          step={1}
                          value={settings.micGateSensitivity}
                          disabled={!settings.micVoiceGate}
                          title={
                            settings.micVoiceGate
                              ? "Higher values reject loud mechanical keyboards and coughs more aggressively"
                              : "Turn on Voice Activity Gate above to adjust sensitivity"
                          }
                          style={{
                            "--range-pct": `${Math.min(100, Math.max(0, settings.micGateSensitivity))}%`,
                          } as CSSProperties}
                          onChange={(e) =>
                            onPatchSettings({ micGateSensitivity: Number(e.target.value) })
                          }
                          className="kage-range w-full"
                        />
                        <div className="flex items-center justify-between text-[10px] text-[#94897E]">
                          <span>0% Lenient</span>
                          <span>Higher values reject loud mechanical keyboards &amp; coughs</span>
                          <span>100% Strict</span>
                        </div>
                      </label>
                    ) : (
                      <label className="flex flex-col gap-1.5 text-xs">
                        <div className="flex items-center justify-between gap-2">
                          <span className={settings.micVoiceGate ? "font-medium text-[#F3ECE4]" : "font-medium text-[#94897E]"}>
                            Manual Input Threshold
                          </span>
                          <span className="font-mono tabular-nums text-[#E6C29F]">
                            {settings.micGateThresholdDb} dB
                          </span>
                        </div>
                        <input
                          type="range"
                          min={-70}
                          max={-10}
                          step={1}
                          value={settings.micGateThresholdDb}
                          disabled={!settings.micVoiceGate}
                          title={
                            settings.micVoiceGate
                              ? `Manual input gate threshold: ${settings.micGateThresholdDb} dB`
                              : "Turn on Voice Activity Gate above to adjust threshold"
                          }
                          style={{
                            "--range-pct": `${Math.min(100, Math.max(0, ((settings.micGateThresholdDb + 70) / 60) * 100))}%`,
                          } as CSSProperties}
                          onChange={(e) =>
                            onPatchSettings({ micGateThresholdDb: Number(e.target.value) })
                          }
                          className="kage-range w-full"
                        />
                        <div className="flex items-center justify-between font-mono text-[10px] text-[#94897E]">
                          <span>-70 dB (Most open)</span>
                          <span>Matches brass marker on meter above</span>
                          <span>-10 dB (Strictest)</span>
                        </div>
                      </label>
                    )}
                  </div>

                  {/* Bottom Row: Voice Hold Time + 80 Hz Rumble Filter */}
                  <div className="grid gap-3 border-t border-[#282320] pt-2.5 sm:grid-cols-2 sm:items-center">
                    <label className="flex flex-col gap-1 text-xs">
                      <div className="flex items-center justify-between gap-2">
                        <span className={settings.micVoiceGate ? "font-medium text-[#F3ECE4]" : "font-medium text-[#94897E]"}>
                          Voice Hold Time
                        </span>
                        <span className="font-mono tabular-nums text-[#E6C29F]">
                          {settings.micGateHoldMs} ms
                        </span>
                      </div>
                      <input
                        type="range"
                        min={40}
                        max={400}
                        step={10}
                        value={Math.min(400, Math.max(40, settings.micGateHoldMs))}
                        disabled={!settings.micVoiceGate}
                        title={
                          settings.micVoiceGate
                            ? "Keeps gate open briefly between words so sentence endings aren't clipped"
                            : "Turn on Voice Activity Gate above to adjust hold time"
                        }
                        style={{
                          "--range-pct": `${Math.min(100, Math.max(0, ((settings.micGateHoldMs - 40) / (400 - 40)) * 100))}%`,
                        } as CSSProperties}
                        onChange={(e) =>
                          onPatchSettings({ micGateHoldMs: Number(e.target.value) })
                        }
                        className="kage-range w-full"
                      />
                      <span className="text-[10px] leading-snug text-[#94897E]">
                        Keeps gate open briefly between words so sentence endings aren&apos;t clipped.
                      </span>
                    </label>

                    <div className="flex items-center justify-between gap-3 rounded-[8px] border border-[#282320] bg-[#0A0908] px-3 py-2">
                      <div className="min-w-0">
                        <div className="text-xs font-medium text-[#F3ECE4]">
                          80 Hz Rumble Filter
                        </div>
                        <div className="text-[10px] leading-snug text-[#94897E]">
                          Cuts desk thumps and low fan rumble.
                        </div>
                      </div>
                      <ToggleSwitch
                        checked={settings.micHighpassFilter}
                        onChange={(v) => onPatchSettings({ micHighpassFilter: v })}
                        ariaLabel="80 Hz Rumble Filter"
                      />
                    </div>
                  </div>
                </>
              )}
            </div>
          </div>
        </section>

        <section aria-label="Storage Settings" className="bezel-outer">
          <div className="bezel-inner flex h-full flex-col gap-3 p-5">
            <div className="flex items-center justify-between gap-2">
              <h2 className="font-display text-2xl text-[#F3ECE4]">Storage & Saving</h2>
              {diskFreeBytes !== null && (
                <span className="font-mono text-xs tabular-nums text-[#E6C29F]">
                  {formatBytes(diskFreeBytes)} free
                </span>
              )}
            </div>

            <div className="rounded-[8px] border border-[#282320] bg-[#0A0908] px-3 py-2 font-mono text-xs text-[#B5AA9F] truncate" title={settings.outputDir}>
              {settings.outputDir}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={busy}
                onClick={onChooseOutputFolder}
                className="inline-flex items-center gap-1.5 rounded-[8px] border border-[#6E655E] bg-[#1A1715] px-3 py-1.5 text-xs font-medium text-[#F3ECE4] hover:border-[#E6C29F] disabled:opacity-50"
              >
                <IconFolder className="h-3.5 w-3.5" />
                <span>Change Folder</span>
              </button>
              <button
                type="button"
                onClick={onOpenOutputFolder}
                className="rounded-[8px] border border-[#6E655E] bg-[#12100E] px-3 py-1.5 text-xs text-[#B5AA9F] hover:border-[#E6C29F] hover:text-[#F3ECE4]"
              >
                {mac ? "Reveal in Finder" : "Open in Explorer"}
              </button>
              {!confirmCleanup ? (
                <button
                  type="button"
                  disabled={busy || settings.autoCleanupDays <= 0}
                  title={
                    settings.autoCleanupDays <= 0
                      ? "Set Auto-cleanup Retention above 0 days to enable cleanup"
                      : `Delete un-starred clips older than ${settings.autoCleanupDays} days (asks for confirmation)`
                  }
                  onClick={() => setConfirmCleanup(true)}
                  className="rounded-[8px] border border-[#6E655E] bg-[#12100E] px-3 py-1.5 text-xs text-[#B5AA9F] hover:border-[#E6C29F] disabled:opacity-40"
                >
                  Run Cleanup Now
                </button>
              ) : (
                <div className="inline-flex items-center gap-1.5">
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => {
                      setConfirmCleanup(false);
                      onCleanupNow();
                    }}
                    className="rounded-[8px] bg-[#C92A32] px-3 py-1.5 text-xs font-semibold text-white hover:bg-[#D9363E]"
                  >
                    Confirm Delete ({settings.autoCleanupDays}d+)
                  </button>
                  <button
                    type="button"
                    onClick={() => setConfirmCleanup(false)}
                    className="rounded-[8px] border border-[#6E655E] bg-[#12100E] px-2.5 py-1.5 text-xs text-[#B5AA9F] hover:text-[#F3ECE4]"
                  >
                    Cancel
                  </button>
                </div>
              )}
            </div>

            {settings.autoCleanupDays <= 0 && (
              <p className="text-[11px] text-[#94897E]">
                Run Cleanup Now is disabled while retention is set to 0 days (keep forever).
              </p>
            )}

            <label className="mt-1 flex items-center justify-between gap-4 text-xs">
              <div>
                <div className="font-medium text-[#F3ECE4]">Auto-cleanup Retention (Days)</div>
                <div className="text-[11px] text-[#94897E]">
                  Deletes un-starred clips older than this many days on launch (0 keeps all clips forever).
                </div>
              </div>
              <input
                type="number"
                min={0}
                max={365}
                value={settings.autoCleanupDays}
                onChange={(e) => {
                  const n = Number(e.target.value);
                  onPatchSettings({
                    autoCleanupDays: Number.isFinite(n)
                      ? Math.min(365, Math.max(0, Math.round(n)))
                      : 0,
                  });
                }}
                className="w-20 rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-2.5 py-1.5 text-right font-mono text-xs text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
              />
            </label>

            <div className="divide-y divide-[#282320] border-t border-[#282320]">
              <ToggleRow
                label="Organize Clips by Game Subfolder"
                hint="Saves each clip inside a subfolder named after the detected game."
                checked={settings.organizeByGame}
                onChange={(v) => onPatchSettings({ organizeByGame: v })}
              />
              <ToggleRow
                label="Open Trimmer After Save (Desktop / KAGE Focus Only)"
                hint="Opens the trimmer automatically when you save from KAGE or on the desktop. Never interrupts or steals focus while a game is active."
                checked={settings.openTrimmerAfterSave}
                onChange={(v) => onPatchSettings({ openTrimmerAfterSave: v })}
              />
              <ToggleRow
                label="Save Confirmation Chime"
                hint="Plays a brief two-note chime when an Instant Replay or Recording finishes saving."
                checked={settings.playSaveSound}
                onChange={(v) => onPatchSettings({ playSaveSound: v })}
              />
            </div>
          </div>
        </section>
      </div>

      {/* Privacy, Adaptive ECO & App Behavior */}
      <section aria-label="Privacy Power and Behavior" className="bezel-outer">
        <div className="bezel-inner flex flex-col gap-3 p-5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="font-display text-2xl text-[#F3ECE4]">
              Privacy, Adaptive ECO & App Behavior
            </h2>
            {powerNow && (
              <span className="font-mono text-xs tabular-nums text-[#B5AA9F]">
                {powerNow.onBattery ? `Battery ${powerNow.batteryPercent}%` : "AC Power"} · Free RAM {(powerNow.availableRamBytes / 1024 ** 3).toFixed(1)} GB
              </span>
            )}
          </div>

          <div className="divide-y divide-[#282320]">
            <ToggleRow
              label="Privacy Pause"
              badge={stats.privacy_active ? "ACTIVE NOW" : undefined}
              hint={
                mac
                  ? "Pauses and clears the Replay Buffer after 10s whenever Finder or KAGE is focused, then resumes automatically when you switch back to a game."
                  : "Pauses and clears the Replay Buffer after 10s whenever Windows Desktop or KAGE is focused, then resumes automatically when you switch back to a game."
              }
              checked={settings.privacyPauseWhenUnfocused}
              onChange={(v) => onPatchSettings({ privacyPauseWhenUnfocused: v })}
            />
            <ToggleRow
              label="Auto-Save Last 30s on Game Exit"
              hint="Automatically saves an Instant Replay of the last 30s when a game closes after at least 10s of focus."
              checked={settings.autosaveOnGameExit}
              onChange={(v) => onPatchSettings({ autosaveOnGameExit: v })}
            />
            <ToggleRow
              label="Adaptive ECO"
              badge={ecoActive ? "ACTIVE NOW" : undefined}
              hint="Shortens the Replay Buffer to 30s (and caps future starts to 30 fps) automatically when laptop battery or free RAM drops below your thresholds below."
              checked={settings.adaptiveEco}
              onChange={(v) => onPatchSettings({ adaptiveEco: v })}
            />
            {settings.adaptiveEco && (
              <div className="grid gap-3 py-3 sm:grid-cols-2">
                <label className="flex items-center justify-between gap-3 rounded-[8px] border border-[#282320] bg-[#0D0B0A] px-3 py-2 text-xs">
                  <span className="text-[#B5AA9F]">Battery threshold (%)</span>
                  <input
                    type="number"
                    min={5}
                    max={90}
                    value={settings.ecoBatteryThresholdPct}
                    onChange={(e) => {
                      const n = Number(e.target.value);
                      onPatchSettings({
                        ecoBatteryThresholdPct: Number.isFinite(n)
                          ? Math.min(90, Math.max(5, Math.round(n)))
                          : 30,
                      });
                    }}
                    className="w-20 rounded-[6px] border border-[#6E655E] bg-[#0A0908] px-2 py-1 text-right font-mono text-xs text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
                  />
                </label>
                <label className="flex items-center justify-between gap-3 rounded-[8px] border border-[#282320] bg-[#0D0B0A] px-3 py-2 text-xs">
                  <span className="text-[#B5AA9F]">Min free RAM (GB)</span>
                  <input
                    type="number"
                    min={1}
                    max={64}
                    value={settings.ecoRamFreeGbs}
                    onChange={(e) => {
                      const n = Number(e.target.value);
                      onPatchSettings({
                        ecoRamFreeGbs: Number.isFinite(n)
                          ? Math.min(64, Math.max(1, Math.round(n)))
                          : 4,
                      });
                    }}
                    className="w-20 rounded-[6px] border border-[#6E655E] bg-[#0A0908] px-2 py-1 text-right font-mono text-xs text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
                  />
                </label>
              </div>
            )}
            <ToggleRow
              label="Minimize to System Tray on Close"
              hint="Hides KAGE to the Windows system tray when you close the window, keeping hotkeys active while freeing UI memory."
              checked={settings.minimizeToTray}
              onChange={(v) => onPatchSettings({ minimizeToTray: v })}
            />
            <ToggleRow
              label="Start Replay Buffer on Launch"
              hint={
                mac
                  ? "Turns on the Replay Buffer automatically when KAGE opens once Screen Recording permission is granted."
                  : "Turns on the Replay Buffer automatically whenever KAGE starts."
              }
              checked={settings.autostartBuffer}
              onChange={(v) => onPatchSettings({ autostartBuffer: v })}
            />
            <ToggleRow
              label={mac ? "Launch KAGE at Login" : "Launch KAGE at Windows Startup"}
              hint={`Starts minimized in the background, ready for ${formatHotkeyLabel(settings.hotkeySave, mac)} and ${formatHotkeyLabel(settings.hotkeyRecord, mac)}.`}
              checked={settings.launchAtStartup}
              onChange={(v) => onPatchSettings({ launchAtStartup: v })}
            />
            <ToggleRow
              label="Keep Window Always on Top"
              hint="Pins the KAGE Studio window above normal desktop windows."
              checked={settings.alwaysOnTop}
              onChange={(v) => onPatchSettings({ alwaysOnTop: v })}
            />
          </div>

          <div className="mt-2 flex flex-wrap items-center justify-between gap-2 border-t border-[#282320] pt-3 text-xs text-[#94897E]">
            <span>KAGE Studio v2.2.0</span>
            <span>Local capture engine with zero cloud uploads or telemetry.</span>
          </div>
        </div>
      </section>
    </div>
  );
}
