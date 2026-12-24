import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { HotkeyField } from "../components/HotkeyField";
import {
  IconCheck,
  IconExternal,
  IconMic,
  IconPlay,
  IconPlus,
  IconRefresh,
  IconScissors,
  IconStopSquare,
  IconTrash,
} from "../components/Icons";
import { SoundTrimModal } from "../components/SoundTrimModal";
import { ToggleSwitch } from "../components/ToggleSwitch";
import { kage } from "../lib/bridge";
import { formatBytes } from "../lib/format";
import { isMacPlatform } from "../lib/platform";
import { soundboardCopy } from "../lib/soundboardCopy";
import {
  MISSING_MODIFIER_ERROR,
  STOP_ALL_SLOT_ID,
  SUGGEST_TRIM_THRESHOLD_MS,
  extractFileName,
  formatSlotDuration,
  friendsCanHear,
  setupSteps,
  soundboardConflict,
  validateSoundboardHotkey,
  virtualMicStatusLabel,
} from "../lib/soundboardState";
import type {
  AppSettings,
  AudioDevice,
  MacPermissionsStatus,
  MicMeterSnapshot,
  SoundSlot,
  SoundboardRuntime,
  VirtualMicStatus,
} from "../lib/types";

interface SoundboardViewProps {
  settings: AppSettings;
  audioDevices: AudioDevice[];
  onSettingsChange: (next: AppSettings) => void;
  onToast: (kind: "ok" | "err" | "warn" | "info", title: string, detail?: string) => void;
  autoTrimSlotId?: string | null;
  onAutoTrimConsumed?: () => void;
  macPermissions: MacPermissionsStatus | null;
  permissionBusy: boolean;
  onRequestPermission: (kind: "microphone") => void;
  onOpenPrivacySettings: (kind: "microphone") => void;
}

const EMPTY_RUNTIME: SoundboardRuntime = {
  virtualMic: "off",
  virtualMicError: null,
  cable: {
    detected: false,
    deviceId: null,
    isDefaultOutput: false,
    inputName: null,
  },
  playing: 0,
  cacheBytes: 0,
};

const EMPTY_METER: MicMeterSnapshot = {
  active: false,
  denoiseActive: false,
  inputDb: -75,
  outputDb: -75,
  vadProb: 0,
  gateOpen: false,
};

function statusBadgeStyle(status: VirtualMicStatus): {
  pill: string;
  dot: string;
} {
  switch (status) {
    case "running":
      return {
        pill: "border-[#4ADE80]/60 bg-[#101A14] text-[#4ADE80]",
        dot: "bg-[#4ADE80]",
      };
    case "starting":
    case "no-cable":
    case "mic-missing":
      return {
        pill: "border-[#F5B971]/60 bg-[#1B1610] text-[#F5B971]",
        dot: "bg-[#F5B971]",
      };
    case "cable-is-default-output":
    case "error":
      return {
        pill: "border-[#FF6B6F]/60 bg-[#241112] text-[#FF6B6F]",
        dot: "bg-[#FF6B6F]",
      };
    case "off":
    default:
      return {
        pill: "border-[#282320] bg-[#0D0B0A] text-[#94897E]",
        dot: "bg-[#6E655E]",
      };
  }
}

export function SoundboardView({
  settings,
  audioDevices,
  onSettingsChange,
  onToast,
  autoTrimSlotId,
  onAutoTrimConsumed,
  macPermissions,
  permissionBusy,
  onRequestPermission,
  onOpenPrivacySettings,
}: SoundboardViewProps) {
  const native = kage.isTauri();
  const mac = isMacPlatform();
  const [runtime, setRuntime] = useState<SoundboardRuntime>(EMPTY_RUNTIME);
  const copy = soundboardCopy(runtime.cable.inputName, mac);
  const [meter, setMeter] = useState<MicMeterSnapshot>(EMPTY_METER);
  const [guideOverride, setGuideOverride] = useState<boolean | null>(null);
  const [checkingCable, setCheckingCable] = useState(false);
  const [busyToggle, setBusyToggle] = useState(false);

  const [capturingTarget, setCapturingTarget] = useState<string | null>(null);
  const [globalError, setGlobalError] = useState<string | null>(null);
  const [slotErrors, setSlotErrors] = useState<Record<string, string>>({});
  const [playingSlotIds, setPlayingSlotIds] = useState<Record<string, number>>({});
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [editingNameId, setEditingNameId] = useState<string | null>(null);
  const [editingNameValue, setEditingNameValue] = useState("");
  const [trimSlotId, setTrimSlotId] = useState<string | null>(null);

  const fileInputRef = useRef<HTMLInputElement>(null);
  const stateInFlightRef = useRef(false);
  const meterInFlightRef = useRef(false);
  const playTimersRef = useRef<Map<string, number>>(new Map());

  const refreshState = useCallback(async () => {
    if (stateInFlightRef.current) return;
    stateInFlightRef.current = true;
    try {
      const next = await kage.soundboard.getState();
      setRuntime(next);
    } catch {
      /* ignore transient poll error */
    } finally {
      stateInFlightRef.current = false;
    }
  }, []);

  // Poll runtime state every 1s ONLY while Soundboard tab is mounted and window is visible
  useEffect(() => {
    let timer: number | null = null;
    let disposed = false;
    let unlistenHidden: (() => void) | null = null;

    const stopPolling = () => {
      if (timer !== null) {
        window.clearInterval(timer);
        timer = null;
      }
    };

    const startPolling = () => {
      if (document.hidden || disposed) return;
      void refreshState();
      if (timer === null) {
        timer = window.setInterval(() => {
          if (document.hidden) {
            stopPolling();
            return;
          }
          void refreshState();
        }, 1000);
      }
    };

    const onVisibilityChange = () => {
      if (document.hidden) stopPolling();
      else startPolling();
    };

    startPolling();
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("focus", startPolling);
    void kage.onDeckHidden(stopPolling).then((fn) => {
      if (disposed) fn();
      else unlistenHidden = fn;
    });

    return () => {
      disposed = true;
      stopPolling();
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("focus", startPolling);
      unlistenHidden?.();
    };
  }, [refreshState]);

  // Poll live mic meter every 110ms ONLY while tab is visible, window is shown, and Virtual Mic is enabled
  useEffect(() => {
    if (!settings.virtualMicEnabled) {
      setMeter(EMPTY_METER);
      return;
    }

    let timer: number | null = null;
    let disposed = false;
    let unlistenHidden: (() => void) | null = null;

    const pollMeter = async () => {
      if (meterInFlightRef.current || disposed || document.hidden) return;
      meterInFlightRef.current = true;
      try {
        const snap = await kage.soundboard.getMeter();
        if (!disposed) setMeter(snap);
      } catch {
        /* ignore */
      } finally {
        meterInFlightRef.current = false;
      }
    };

    const stopPolling = () => {
      if (timer !== null) {
        window.clearInterval(timer);
        timer = null;
      }
    };

    const startPolling = () => {
      if (document.hidden || disposed) return;
      void pollMeter();
      if (timer === null) {
        timer = window.setInterval(() => {
          if (document.hidden) {
            stopPolling();
            return;
          }
          void pollMeter();
        }, 110);
      }
    };

    const onVisibilityChange = () => {
      if (document.hidden) stopPolling();
      else startPolling();
    };

    startPolling();
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("focus", startPolling);
    void kage.onDeckHidden(stopPolling).then((fn) => {
      if (disposed) fn();
      else unlistenHidden = fn;
    });

    return () => {
      disposed = true;
      stopPolling();
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("focus", startPolling);
      unlistenHidden?.();
    };
  }, [settings.virtualMicEnabled]);

  // Open trim modal automatically when requested externally (e.g. single >15 s file dropped)
  useEffect(() => {
    if (!autoTrimSlotId) return;
    if (settings.soundboardSlots.some((s) => s.id === autoTrimSlotId)) {
      setTrimSlotId(autoTrimSlotId);
      onAutoTrimConsumed?.();
    }
  }, [autoTrimSlotId, onAutoTrimConsumed, settings.soundboardSlots]);

  // Clean up any active play highlight timers on unmount
  useEffect(() => {
    const timers = playTimersRef.current;
    return () => {
      timers.forEach((id) => window.clearTimeout(id));
      timers.clear();
    };
  }, []);

  const steps = setupSteps(settings, runtime);
  const canFriendsHear = friendsCanHear(settings, runtime);
  const guideExpanded = guideOverride !== null ? guideOverride : !steps.complete;
  const vmStyle = statusBadgeStyle(runtime.virtualMic);
  const selectedMicId = settings.virtualMicInputDeviceId ?? settings.micDeviceId ?? "default";

  const meterLive = settings.virtualMicEnabled && runtime.virtualMic === "running" && meter.active;
  const inputDbClamped = Math.max(-70, Math.min(0, meterLive ? meter.inputDb : -70));
  const outputDbClamped = Math.max(-70, Math.min(0, meterLive ? meter.outputDb : -70));
  const inputLevelPct = ((inputDbClamped + 70) / 70) * 100;
  const outputLevelPct = ((outputDbClamped + 70) / 70) * 100;

  const setSlotError = (slotId: string, msg: string | null) => {
    setSlotErrors((prev) => {
      if (msg === null) {
        if (!(slotId in prev)) return prev;
        const next = { ...prev };
        delete next[slotId];
        return next;
      }
      return { ...prev, [slotId]: msg };
    });
  };

  const handleToggleSoundboard = async (enabled: boolean) => {
    setBusyToggle(true);
    setGlobalError(null);
    try {
      const next = await kage.soundboard.setEnabled(enabled);
      onSettingsChange(next);
      void refreshState();
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setGlobalError(msg);
      onToast("err", "Could not toggle Soundboard", msg);
    } finally {
      setBusyToggle(false);
    }
  };

  const handleSetVirtualMic = async (enabled: boolean, deviceId: string | null) => {
    setBusyToggle(true);
    setGlobalError(null);
    try {
      const normalizedDevice = deviceId === "default" ? null : deviceId;
      const next = await kage.soundboard.setVirtualMic(enabled, normalizedDevice);
      onSettingsChange(next);
      await refreshState();
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setGlobalError(msg);
      onToast("err", "Virtual Mic error", msg);
    } finally {
      setBusyToggle(false);
    }
  };

  const handleSetAudio = async (patch: {
    monitor?: boolean;
    monitorVolume?: number;
    friendsVolume?: number;
    repressStops?: boolean;
  }) => {
    try {
      const next = await kage.soundboard.setAudio(patch);
      onSettingsChange(next);
    } catch (e) {
      onToast("err", "Could not update audio mix", e instanceof Error ? e.message : String(e));
    }
  };

  const handleAddSoundPath = async (filePath: string) => {
    setGlobalError(null);
    const prevIds = new Set(settings.soundboardSlots.map((s) => s.id));
    try {
      const next = await kage.soundboard.addSlot(filePath);
      onSettingsChange(next);
      onToast("ok", "Sound added", extractFileName(filePath));
      const added =
        next.soundboardSlots.find((s) => !prevIds.has(s.id)) ??
        next.soundboardSlots[next.soundboardSlots.length - 1];
      if (added && (added.durationMs ?? 0) > SUGGEST_TRIM_THRESHOLD_MS) {
        setTrimSlotId(added.id);
      }
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setGlobalError(msg);
      onToast("err", "Could not add sound", msg);
    }
  };

  const handlePickSound = async () => {
    setGlobalError(null);
    if (!native) {
      fileInputRef.current?.click();
      return;
    }
    try {
      const selected = await open({
        multiple: false,
        directory: false,
        title: "Add sound",
        filters: [{ name: "Audio", extensions: ["wav", "mp3", "ogg", "flac"] }],
      });
      if (typeof selected === "string" && selected.length > 0) {
        await handleAddSoundPath(selected);
      }
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setGlobalError(msg);
      onToast("err", "Could not open file picker", msg);
    }
  };

  const handleAssignSlotHotkey = async (slot: SoundSlot, combo: string) => {
    const validationErr = validateSoundboardHotkey(combo);
    if (validationErr) {
      setSlotError(slot.id, validationErr);
      setCapturingTarget(null);
      return;
    }
    const conflict = soundboardConflict(settings, combo, slot.id);
    if (conflict) {
      setSlotError(slot.id, `Conflicts with ${conflict}`);
      setCapturingTarget(null);
      return;
    }
    setSlotError(slot.id, null);
    setCapturingTarget(null);
    try {
      const next = await kage.soundboard.updateSlot(slot.id, { hotkey: combo });
      onSettingsChange(next);
    } catch (e) {
      setSlotError(slot.id, e instanceof Error ? e.message : String(e));
    }
  };

  const handleClearSlotHotkey = async (slot: SoundSlot) => {
    setSlotError(slot.id, null);
    setCapturingTarget(null);
    try {
      const next = await kage.soundboard.updateSlot(slot.id, { hotkey: null });
      onSettingsChange(next);
    } catch (e) {
      setSlotError(slot.id, e instanceof Error ? e.message : String(e));
    }
  };

  const handleAssignStopAllHotkey = async (combo: string) => {
    const validationErr = validateSoundboardHotkey(combo);
    if (validationErr) {
      setGlobalError(validationErr);
      setCapturingTarget(null);
      return;
    }
    const conflict = soundboardConflict(settings, combo, STOP_ALL_SLOT_ID);
    if (conflict) {
      setGlobalError(`Conflicts with ${conflict}`);
      setCapturingTarget(null);
      return;
    }
    setGlobalError(null);
    setCapturingTarget(null);
    try {
      const next = await kage.soundboard.setStopAllHotkey(combo);
      onSettingsChange(next);
    } catch (e) {
      setGlobalError(e instanceof Error ? e.message : String(e));
    }
  };

  const handleSlotVolume = async (slot: SoundSlot, volume: number) => {
    try {
      const next = await kage.soundboard.updateSlot(slot.id, { volume });
      onSettingsChange(next);
    } catch (e) {
      setSlotError(slot.id, e instanceof Error ? e.message : String(e));
    }
  };

  const handleCommitSlotName = async (slot: SoundSlot) => {
    const trimmed = editingNameValue.trim();
    setEditingNameId(null);
    if (!trimmed || trimmed === slot.name) return;
    try {
      const next = await kage.soundboard.updateSlot(slot.id, { name: trimmed });
      onSettingsChange(next);
    } catch (e) {
      setSlotError(slot.id, e instanceof Error ? e.message : String(e));
    }
  };

  const handlePlaySlot = async (slot: SoundSlot) => {
    setSlotError(slot.id, null);
    try {
      await kage.soundboard.play(slot.id);
      const prevTimer = playTimersRef.current.get(slot.id);
      if (prevTimer !== undefined) window.clearTimeout(prevTimer);
      setPlayingSlotIds((prev) => ({ ...prev, [slot.id]: Date.now() }));
      const nextTimer = window.setTimeout(() => {
        playTimersRef.current.delete(slot.id);
        setPlayingSlotIds((prev) => {
          if (!(slot.id in prev)) return prev;
          const copy = { ...prev };
          delete copy[slot.id];
          return copy;
        });
      }, 2000);
      playTimersRef.current.set(slot.id, nextTimer);
      void refreshState();
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setSlotError(slot.id, msg);
      onToast("err", `Could not play ${slot.name}`, msg);
    }
  };

  const handleStopAll = async () => {
    try {
      await kage.soundboard.stopAll();
      playTimersRef.current.forEach((id) => window.clearTimeout(id));
      playTimersRef.current.clear();
      setPlayingSlotIds({});
      void refreshState();
    } catch (e) {
      onToast("err", "Could not stop sounds", e instanceof Error ? e.message : String(e));
    }
  };

  const handleDeleteSlot = async (slot: SoundSlot) => {
    setConfirmDeleteId(null);
    try {
      const next = await kage.soundboard.deleteSlot(slot.id);
      onSettingsChange(next);
      setSlotError(slot.id, null);
      onToast("warn", "Sound removed", slot.name);
    } catch (e) {
      onToast("err", "Could not delete sound", e instanceof Error ? e.message : String(e));
    }
  };

  const handleRecheckCable = async () => {
    setCheckingCable(true);
    try {
      await refreshState();
    } finally {
      setCheckingCable(false);
    }
  };

  const handleTestChime = async () => {
    try {
      await kage.soundboard.testChime();
      onToast("info", "Test chime played", "Sent to Virtual Mic and headphones.");
      void refreshState();
    } catch (e) {
      onToast("err", "Test chime failed", e instanceof Error ? e.message : String(e));
    }
  };

  const handleOpenCableDownload = async () => {
    try {
      await kage.openExternalUrl(copy.installUrl);
    } catch (e) {
      onToast("err", "Could not open browser", e instanceof Error ? e.message : String(e));
    }
  };

  const showVirtualMicIssue =
    settings.virtualMicEnabled &&
    (runtime.virtualMic === "no-cable" ||
      runtime.virtualMic === "mic-missing" ||
      runtime.virtualMic === "cable-is-default-output" ||
      runtime.virtualMic === "error");

  return (
    <div className="flex flex-col gap-5 p-6">
      <input
        ref={fileInputRef}
        type="file"
        accept=".wav,.mp3,.ogg,.flac,audio/*"
        className="hidden"
        onChange={(e) => {
          const f = e.currentTarget.files?.[0];
          e.currentTarget.value = "";
          if (f) void handleAddSoundPath(f.name);
        }}
      />

      {/* Page Header + Master Switches */}
      <div className="flex flex-wrap items-end justify-between gap-4">
        <div>
          <h1 className="font-display text-4xl leading-none text-[#F3ECE4]">Soundboard</h1>
          <p className="mt-1.5 text-xs text-[#B5AA9F]">
            {settings.soundboardEnabled && canFriendsHear
              ? `Press a slot hotkey in-game to play sounds to ${copy.listeners}.`
              : `Play sounds to ${copy.listeners}. Zero CPU or RAM when off.`}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-3 rounded-[10px] border border-[#282320] bg-[#12100E] px-3.5 py-2">
          <div className="flex items-center gap-2.5">
            <span className="text-xs font-medium text-[#F3ECE4]">Soundboard</span>
            <ToggleSwitch
              checked={settings.soundboardEnabled}
              disabled={busyToggle}
              onChange={(v) => void handleToggleSoundboard(v)}
              ariaLabel="Soundboard"
            />
          </div>
          <div className="h-5 w-px bg-[#282320]" />
          <div className="flex items-center gap-2.5">
            <span className="text-xs font-medium text-[#F3ECE4]">Virtual Mic</span>
            <ToggleSwitch
              checked={settings.virtualMicEnabled}
              disabled={busyToggle}
              onChange={(v) => void handleSetVirtualMic(v, settings.virtualMicInputDeviceId)}
              ariaLabel="Virtual Mic"
            />
          </div>
          <span
            className={`inline-flex items-center gap-1.5 rounded-[5px] border px-2 py-0.5 font-mono text-[10px] font-semibold ${vmStyle.pill}`}
          >
            <span className={`h-1.5 w-1.5 rounded-full ${vmStyle.dot}`} />
            <span>{virtualMicStatusLabel(runtime.virtualMic, copy)}</span>
          </span>
        </div>
      </div>

      {/* Friends-can't-hear notice when Soundboard is On while Virtual Mic is Off/unavailable */}
      {settings.soundboardEnabled && !canFriendsHear && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-3 rounded-[10px] border border-[#F5B971]/60 bg-[#1B1610] px-4 py-2.5 text-xs"
        >
          <div>
            <div className="font-semibold text-[#F3ECE4]">
              Friends can&apos;t hear this — Virtual Mic is off
            </div>
            <div className="mt-0.5 text-[11px] text-[#B5AA9F]">
              Hotkeys still play to your headphones while Virtual Mic is off.
            </div>
          </div>
          {!settings.virtualMicEnabled && (
            <button
              type="button"
              disabled={busyToggle}
              onClick={() => void handleSetVirtualMic(true, settings.virtualMicInputDeviceId)}
              className="rounded-[7px] border border-[#F5B971]/60 bg-[#241D15] px-3 py-1.5 text-xs font-medium text-[#F5B971] hover:border-[#F5B971]"
            >
              Turn Virtual Mic On
            </button>
          )}
        </div>
      )}

      {/* Setup Guide (Collapsed strip when complete, or Expanded 6-step guide) */}
      {!guideExpanded ? (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-[10px] border border-[#282320] bg-[#12100E] px-4 py-2.5">
          <div className="flex flex-wrap items-center gap-3">
            <span className="inline-flex items-center gap-1.5 rounded-[5px] border border-[#4ADE80]/60 bg-[#101A14] px-2.5 py-0.5 font-mono text-[11px] font-semibold text-[#4ADE80]">
              <IconCheck className="h-3 w-3" />
              <span>Setup complete</span>
            </span>
            <span className="text-xs text-[#B5AA9F]">
              {copy.cableName} detected · Virtual Mic running · {mac ? copy.voiceApps : "Discord & Valorant"} receive voice + sounds.
            </span>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => void handleTestChime()}
              className="rounded-[7px] border border-[#E6C29F]/60 bg-[#241D15] px-3 py-1 text-xs font-medium text-[#E6C29F] hover:border-[#E6C29F]"
            >
              Test
            </button>
            <button
              type="button"
              onClick={() => setGuideOverride(true)}
              className="rounded-[7px] border border-[#6E655E] bg-[#0D0B0A] px-3 py-1 text-xs text-[#B5AA9F] hover:border-[#E6C29F] hover:text-[#F3ECE4]"
            >
              Show guide
            </button>
          </div>
        </div>
      ) : (
        <section aria-label="Setup Guide" className="bezel-outer">
          <div className="bezel-inner flex flex-col gap-3.5 p-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2.5">
                <h2 className="font-display text-2xl text-[#F3ECE4]">Setup Guide</h2>
                <span
                  className={`inline-flex items-center gap-1 rounded-[5px] border px-2 py-0.5 font-mono text-[10px] font-semibold ${
                    steps.complete
                      ? "border-[#4ADE80]/60 bg-[#101A14] text-[#4ADE80]"
                      : "border-[#F5B971]/60 bg-[#1B1610] text-[#F5B971]"
                  }`}
                >
                  {steps.complete ? "Setup complete" : "Setup needed"}
                </span>
                <span className="text-xs text-[#B5AA9F]">
                  Follow these 6 steps once so friends hear your voice and sounds.
                </span>
              </div>
              <button
                type="button"
                onClick={() => setGuideOverride(false)}
                className="rounded-[7px] border border-[#6E655E] bg-[#0D0B0A] px-2.5 py-1 text-xs text-[#B5AA9F] hover:border-[#E6C29F] hover:text-[#F3ECE4]"
              >
                Hide guide
              </button>
            </div>

            <div className="grid gap-3 lg:grid-cols-2">
              {/* Left Column: Steps 1-3 */}
              <div className="flex flex-col gap-3">
                {/* Step 1 */}
                <div className="flex items-start justify-between gap-3 rounded-[9px] border border-[#282320] bg-[#0D0B0A] p-3">
                  <div className="flex items-start gap-2.5 min-w-0">
                    <span className="mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-[#E6C29F] bg-[#241D15] font-mono text-[10px] font-semibold text-[#E6C29F]">
                      1
                    </span>
                    <div className="min-w-0">
                      <div className="text-xs font-medium text-[#F3ECE4]">
                        Install {mac ? copy.installName : "VB-Audio Virtual Cable"}
                      </div>
                      <p className="mt-1 text-[11px] leading-relaxed text-[#B5AA9F]">
                        {copy.installHint}
                      </p>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => void handleOpenCableDownload()}
                    className="inline-flex shrink-0 items-center gap-1.5 rounded-[7px] border border-[#E6C29F]/70 bg-[#241D15] px-2.5 py-1.5 text-[11px] font-medium text-[#E6C29F] hover:border-[#E6C29F]"
                  >
                    <span>Download {copy.installName}</span>
                    <IconExternal className="h-3 w-3" />
                  </button>
                </div>

                {/* Step 2 */}
                <div className="flex flex-col gap-2 rounded-[9px] border border-[#282320] bg-[#0D0B0A] p-3">
                  <div className="flex items-center gap-2.5">
                    <span
                      className={`flex h-5 w-5 shrink-0 items-center justify-center rounded-full border font-mono text-[10px] font-semibold ${
                        steps.cable
                          ? "border-[#4ADE80] bg-[#101A14] text-[#4ADE80]"
                          : "border-[#F5B971] bg-[#1B1610] text-[#F5B971]"
                      }`}
                    >
                      {steps.cable ? <IconCheck className="h-3 w-3" /> : "2"}
                    </span>
                    <span className="text-xs font-medium text-[#F3ECE4]">
                      Check {copy.installName} detection
                    </span>
                  </div>
                  <div className="flex flex-wrap items-center gap-2 pl-7">
                    <span
                      className={`rounded-[6px] border px-2.5 py-1 font-mono text-[11px] font-medium ${
                        steps.cable
                          ? "border-[#4ADE80]/60 bg-[#101A14] text-[#4ADE80]"
                          : "border-[#F5B971]/60 bg-[#1B1610] text-[#F5B971]"
                      }`}
                    >
                      {steps.cable ? `${copy.cableName} detected` : `${copy.installName} not detected`}
                    </span>
                    <button
                      type="button"
                      disabled={checkingCable}
                      onClick={() => void handleRecheckCable()}
                      className="inline-flex items-center gap-1 rounded-[6px] border border-[#6E655E] bg-[#12100E] px-2.5 py-1 text-[11px] font-medium text-[#F3ECE4] hover:border-[#E6C29F] disabled:opacity-50"
                    >
                      <IconRefresh className="h-3 w-3" />
                      <span>{checkingCable ? "Checking..." : "Re-check"}</span>
                    </button>
                  </div>
                </div>

                {/* Step 3 */}
                <div className="flex items-start gap-2.5 rounded-[9px] border border-[#282320] bg-[#0D0B0A] p-3">
                  <span
                    className={`mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-full border font-mono text-[10px] font-semibold ${
                      steps.virtualMicOn
                        ? "border-[#4ADE80] bg-[#101A14] text-[#4ADE80]"
                        : "border-[#6E655E] bg-[#1A1715] text-[#B5AA9F]"
                    }`}
                  >
                    {steps.virtualMicOn ? <IconCheck className="h-3 w-3" /> : "3"}
                  </span>
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-[#F3ECE4]">
                      Turn on Virtual Mic in KAGE
                    </div>
                    <p className="mt-1 text-[11px] leading-relaxed text-[#B5AA9F]">
                      Pick your real microphone below and turn Virtual Mic on. Your AI Denoise settings from Settings apply automatically.
                    </p>
                  </div>
                </div>
              </div>

              {/* Right Column: Steps 4-6 */}
              <div className="flex flex-col gap-3">
                {/* Step 4 */}
                <div className="flex items-start gap-2.5 rounded-[9px] border border-[#282320] bg-[#0D0B0A] p-3">
                  <span className="mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-[#6E655E] bg-[#1A1715] font-mono text-[10px] font-semibold text-[#B5AA9F]">
                    4
                  </span>
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-[#F3ECE4]">
                      Discord: Input Device = &quot;{copy.discordDevice}&quot;
                    </div>
                    <p className="mt-1 text-[11px] leading-relaxed text-[#B5AA9F]">
                      Settings → Voice → Input Device.{" "}
                      <strong className="font-semibold text-[#F3ECE4]">Required:</strong> set Input Mode to Voice Activity and turn off Discord&apos;s Krisp noise suppression (KAGE&apos;s AI Denoise already cleans your mic; Discord&apos;s Krisp would filter the sounds out).
                    </p>
                  </div>
                </div>

                {/* Step 5 */}
                <div className="flex items-start gap-2.5 rounded-[9px] border border-[#282320] bg-[#0D0B0A] p-3">
                  <span className="mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-[#6E655E] bg-[#1A1715] font-mono text-[10px] font-semibold text-[#B5AA9F]">
                    5
                  </span>
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-[#F3ECE4]">
                      {copy.gameTitle}
                    </div>
                    <p className="mt-1 text-[11px] leading-relaxed text-[#B5AA9F]">
                      {copy.gamePath}{" "}
                      <strong className="font-semibold text-[#F3ECE4]">
                        Required for sounds to reach teammates:
                      </strong>{" "}
                      use open mic / voice activation instead of push-to-talk. With push-to-talk, sounds only go through while the talk key is held — KAGE cannot change that.
                    </p>
                  </div>
                </div>

                {/* Step 6 */}
                <div className="flex items-center justify-between gap-3 rounded-[9px] border border-[#282320] bg-[#0D0B0A] p-3">
                  <div className="flex items-start gap-2.5 min-w-0">
                    <span className="mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-[#6E655E] bg-[#1A1715] font-mono text-[10px] font-semibold text-[#B5AA9F]">
                      6
                    </span>
                    <div className="min-w-0">
                      <div className="text-xs font-medium text-[#F3ECE4]">Test your sound</div>
                      <p className="mt-0.5 text-[11px] text-[#B5AA9F]">
                        Plays a short chime into the virtual mic and your headphones.
                      </p>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => void handleTestChime()}
                    className="shrink-0 rounded-[7px] border border-[#E6C29F]/70 bg-[#241D15] px-4 py-1.5 text-xs font-medium text-[#E6C29F] hover:border-[#E6C29F]"
                  >
                    Test
                  </button>
                </div>
              </div>
            </div>

            {/* Required Silence Warning Box */}
            <div className="rounded-[8px] border border-[#F5B971]/60 bg-[#1B1610] px-3.5 py-2.5">
              <div className="font-mono text-[10px] font-semibold uppercase tracking-[0.12em] text-[#F5B971]">
                Important
              </div>
              <p className="mt-0.5 text-xs leading-relaxed text-[#F3ECE4]">
                If KAGE is closed or Virtual Mic is off, your friends will hear silence. Switch Discord back to your real mic, or keep KAGE running.
              </p>
            </div>
          </div>
        </section>
      )}

      {/* Middle Controls Row: Virtual Mic + Headphones & Mix */}
      <div className="grid gap-5 lg:grid-cols-2">
        {/* Virtual Mic Card */}
        <section aria-label="Virtual Mic" className="bezel-outer">
          <div className="bezel-inner flex h-full flex-col gap-3 p-5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2.5">
                <h2 className="font-display text-2xl text-[#F3ECE4]">Virtual Mic</h2>
                <span
                  className={`inline-flex items-center gap-1.5 rounded-[5px] border px-2 py-0.5 font-mono text-[10px] font-semibold ${vmStyle.pill}`}
                >
                  <span className={`h-1.5 w-1.5 rounded-full ${vmStyle.dot}`} />
                  <span>{virtualMicStatusLabel(runtime.virtualMic, copy)}</span>
                </span>
              </div>
              <ToggleSwitch
                checked={settings.virtualMicEnabled}
                disabled={busyToggle}
                onChange={(v) => void handleSetVirtualMic(v, settings.virtualMicInputDeviceId)}
                ariaLabel="Virtual Mic"
              />
            </div>

            <label className="flex flex-col gap-1.5 text-xs">
              <span className="inline-flex items-center gap-1.5 font-medium text-[#F3ECE4]">
                <IconMic className="h-3.5 w-3.5 text-[#E6C29F]" />
                Real Microphone
              </span>
              <select
                value={selectedMicId}
                onChange={(e) => {
                  const val = e.target.value;
                  void handleSetVirtualMic(
                    settings.virtualMicEnabled,
                    val === "default" ? null : val,
                  );
                }}
                className="h-[36px] rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-3 text-xs text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
              >
                {audioDevices.length === 0 ? (
                  <option value="default">Default (System Default)</option>
                ) : (
                  audioDevices.map((dev) => (
                    <option key={dev.id} value={dev.id}>
                      {dev.name}
                    </option>
                  ))
                )}
              </select>
            </label>

            {mac && macPermissions && macPermissions.microphone !== "granted" && (
              <div
                role="alert"
                className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-[#F5B971]/60 bg-[#1B1610] px-3 py-2 text-[11px] text-[#F5B971]"
              >
                <span className="min-w-0 flex-1 leading-snug">
                  {macPermissions.microphone === "denied"
                    ? "Microphone access is denied, so friends can't hear you. Allow KAGE in System Settings."
                    : "KAGE needs microphone access before Virtual Mic can start."}
                </span>
                <button
                  type="button"
                  disabled={permissionBusy}
                  onClick={() =>
                    macPermissions.microphone === "denied"
                      ? onOpenPrivacySettings("microphone")
                      : onRequestPermission("microphone")
                  }
                  className="shrink-0 rounded-[6px] border border-[#F5B971]/60 bg-[#12100E] px-2.5 py-1 font-medium text-[#F5B971] hover:border-[#F5B971] disabled:opacity-50"
                >
                  {macPermissions.microphone === "denied" ? "Open System Settings" : "Grant"}
                </button>
              </div>
            )}

            {showVirtualMicIssue && (
              <div
                role="alert"
                className={`flex flex-wrap items-center justify-between gap-2 rounded-[8px] border px-3 py-2 text-xs ${
                  runtime.virtualMic === "cable-is-default-output" ||
                  runtime.virtualMic === "error"
                    ? "border-[#FF6B6F]/60 bg-[#241112] text-[#FF6B6F]"
                    : "border-[#F5B971]/60 bg-[#1B1610] text-[#F5B971]"
                }`}
              >
                <span className="min-w-0 flex-1 text-[11px] leading-snug">
                  {runtime.virtualMic === "no-cable" &&
                    `Install ${mac ? copy.installName : "VB-Audio Virtual Cable"}, then click Re-check so ${copy.voiceApps} can use it.`}
                  {runtime.virtualMic === "mic-missing" &&
                    ((mac && runtime.virtualMicError) ||
                      "Your selected microphone was unplugged or disabled. Reconnect it or choose another mic above.")}
                  {runtime.virtualMic === "cable-is-default-output" &&
                    copy.echoWarning}
                  {runtime.virtualMic === "error" &&
                    (runtime.virtualMicError ||
                      "Audio device disconnected unexpectedly. Retrying automatically.")}
                </span>
                {runtime.virtualMic === "no-cable" ? (
                  <button
                    type="button"
                    onClick={() => void handleOpenCableDownload()}
                    className="shrink-0 rounded-[6px] border border-[#F5B971]/60 bg-[#12100E] px-2.5 py-1 text-[11px] font-medium text-[#F5B971] hover:border-[#F5B971]"
                  >
                    Download {copy.installName}
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={() => void handleRecheckCable()}
                    className="shrink-0 rounded-[6px] border border-[#6E655E] bg-[#12100E] px-2.5 py-1 text-[11px] font-medium text-[#F3ECE4] hover:border-[#E6C29F]"
                  >
                    Re-check
                  </button>
                )}
              </div>
            )}

            {/* Live Level Meter */}
            <div className="mt-auto rounded-[8px] border border-[#282320] bg-[#0A0908] p-3">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <span className="font-mono text-[10px] uppercase tracking-[0.1em] text-[#94897E]">
                    Mic level {meter.denoiseActive ? "· AI Denoise On" : ""}
                  </span>
                  {meterLive && meter.gateOpen && (
                    <span className="rounded bg-[#101A14] border border-[#4ADE80]/60 px-1.5 py-0.5 font-mono text-[9px] font-semibold text-[#4ADE80]">
                      VOICE ACTIVE
                    </span>
                  )}
                </div>
                <span className="font-mono text-[11px] tabular-nums text-[#E6C29F]">
                  {meterLive ? `${Math.round(meter.outputDb)} dB` : "Idle"}
                </span>
              </div>

              <div className="relative mt-2 h-2.5 w-full overflow-hidden rounded-full border border-[#282320] bg-[#1A1715]">
                <div
                  className="absolute inset-y-0 left-0 rounded-full bg-[#6B5744] transition-[width] duration-75"
                  style={{ width: `${meterLive ? inputLevelPct : 0}%` }}
                />
                <div
                  className="absolute inset-y-0 left-0 rounded-full bg-[#4ADE80] transition-[width] duration-75"
                  style={{ width: `${meterLive ? outputLevelPct : 0}%` }}
                />
              </div>

              <div className="mt-1.5 text-[10px] text-[#94897E]">
                {settings.virtualMicEnabled
                  ? `Sent to ${copy.sentTo} · Restores automatically when KAGE launches`
                  : `Turn on Virtual Mic to send your cleaned mic and sounds to ${copy.voiceApps}.`}
              </div>
            </div>
          </div>
        </section>

        {/* Headphones & Mix Volume Card */}
        <section aria-label="Headphones and Mix" className="bezel-outer">
          <div className="bezel-inner flex h-full flex-col gap-3.5 p-5">
            <div className="flex items-start justify-between gap-4">
              <div className="min-w-0">
                <div className="text-sm font-medium text-[#F3ECE4]">Hear sounds myself</div>
                <p className="mt-0.5 text-[11px] leading-relaxed text-[#94897E]">
                  Plays sounds to your default headphones. Monitored sounds also appear in saved clips; turn off to keep them out of clips.
                </p>
              </div>
              <ToggleSwitch
                checked={settings.soundboardMonitor}
                onChange={(v) => void handleSetAudio({ monitor: v })}
                ariaLabel="Hear sounds myself"
              />
            </div>

            <div className="border-t border-[#282320] pt-3 flex flex-col gap-4">
              <label className="flex flex-col gap-1.5 text-xs">
                <div className="flex items-center justify-between">
                  <span className="font-medium text-[#F3ECE4]">Volume for me</span>
                  <span className="font-mono tabular-nums text-[#E6C29F]">
                    {settings.soundboardMonitorVolume}%
                  </span>
                </div>
                <input
                  type="range"
                  min={0}
                  max={100}
                  step={1}
                  disabled={!settings.soundboardMonitor}
                  value={settings.soundboardMonitorVolume}
                  style={{
                    "--range-pct": `${settings.soundboardMonitorVolume}%`,
                  } as CSSProperties}
                  onChange={(e) =>
                    void handleSetAudio({ monitorVolume: Number(e.target.value) })
                  }
                  className="kage-range w-full"
                />
              </label>

              <label className="flex flex-col gap-1.5 text-xs">
                <div className="flex items-center justify-between">
                  <span className="font-medium text-[#F3ECE4]">Volume to friends</span>
                  <span className="font-mono tabular-nums text-[#E6C29F]">
                    {settings.soundboardFriendsVolume}%
                  </span>
                </div>
                <input
                  type="range"
                  min={0}
                  max={100}
                  step={1}
                  value={settings.soundboardFriendsVolume}
                  style={{
                    "--range-pct": `${settings.soundboardFriendsVolume}%`,
                  } as CSSProperties}
                  onChange={(e) =>
                    void handleSetAudio({ friendsVolume: Number(e.target.value) })
                  }
                  className="kage-range w-full"
                />
              </label>
            </div>
          </div>
        </section>
      </div>

      {/* Sound Slots Card */}
      <section aria-label="Sound Slots" className="bezel-outer">
        <div className="bezel-inner flex flex-col gap-4 p-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-baseline gap-2.5">
              <h2 className="font-display text-2xl text-[#F3ECE4]">Sound Slots</h2>
              <span className="font-mono text-xs tabular-nums text-[#94897E]">
                {settings.soundboardSlots.length}{" "}
                {settings.soundboardSlots.length === 1 ? "sound" : "sounds"}
                {runtime.cacheBytes > 0 ? ` · ${formatBytes(runtime.cacheBytes)} cached` : ""}
              </span>
            </div>

            <div className="flex flex-wrap items-center gap-2.5">
              <div className="flex items-center gap-2">
                <span className="text-xs text-[#B5AA9F]">Stop all hotkey</span>
                <HotkeyField
                  value={settings.soundboardStopAllHotkey}
                  capturing={capturingTarget === STOP_ALL_SLOT_ID}
                  capturingLabel={`Press ${copy.modifiersShort} + key`}
                  ariaLabel="Stop all sounds hotkey"
                  title={`Press ${copy.modifiers} plus a key (Esc to cancel)`}
                  onToggleCapture={() => {
                    setGlobalError(null);
                    setCapturingTarget(
                      capturingTarget === STOP_ALL_SLOT_ID ? null : STOP_ALL_SLOT_ID,
                    );
                  }}
                  onCancel={() => {
                    setCapturingTarget(null);
                    setGlobalError(null);
                  }}
                  onMissingModifier={() => {
                    setGlobalError(MISSING_MODIFIER_ERROR);
                    setCapturingTarget(null);
                  }}
                  onCapture={(combo) => void handleAssignStopAllHotkey(combo)}
                />
              </div>

              <div
                className="flex items-center gap-2"
                title="What happens when you press a sound's hotkey while it is still playing"
              >
                <span className="text-xs text-[#B5AA9F]">Press again</span>
                <div
                  role="radiogroup"
                  aria-label="Press a playing sound's hotkey again to"
                  className="inline-flex rounded-[8px] border border-[#3A332D] bg-[#12100E] p-0.5"
                >
                  {(
                    [
                      { value: true, label: "Stop" },
                      { value: false, label: "Restart" },
                    ] as const
                  ).map((opt) => {
                    const active = settings.soundboardRepressStops === opt.value;
                    return (
                      <button
                        key={opt.label}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        onClick={() => {
                          if (!active) void handleSetAudio({ repressStops: opt.value });
                        }}
                        className={`rounded-[6px] px-2.5 py-1 text-xs font-medium ${
                          active
                            ? "bg-[#E6C29F] text-[#0A0908]"
                            : "text-[#B5AA9F] hover:text-[#F3ECE4]"
                        }`}
                      >
                        {opt.label}
                      </button>
                    );
                  })}
                </div>
              </div>

              {settings.soundboardSlots.length > 0 && (
                <button
                  type="button"
                  onClick={() => void handleStopAll()}
                  className="inline-flex items-center gap-1.5 rounded-[8px] border border-[#C92A32] bg-[#241112] px-3 py-1.5 text-xs font-medium text-[#FF6B6F] hover:bg-[#311618]"
                >
                  <IconStopSquare className="h-3 w-3" />
                  <span>Stop all</span>
                </button>
              )}

              <button
                type="button"
                onClick={() => void handlePickSound()}
                className="inline-flex items-center gap-1.5 rounded-full bg-[#E6C29F] px-4 py-1.5 text-xs font-semibold text-[#0A0908] hover:bg-[#F0D2B4]"
              >
                <IconPlus className="h-3.5 w-3.5" />
                <span>Add sound</span>
              </button>
            </div>
          </div>

          {globalError && (
            <div
              role="alert"
              className="rounded-[8px] border border-[#FF6B6F]/60 bg-[#241112] px-3.5 py-2 text-xs text-[#FF6B6F]"
            >
              {globalError}
            </div>
          )}

          {settings.soundboardSlots.length === 0 ? (
            <div className="flex flex-col items-center justify-center gap-2 rounded-[10px] border border-[#282320] bg-[#0D0B0A] px-6 py-8 text-center">
              <div className="text-sm font-medium text-[#F3ECE4]">No sounds added yet</div>
              <p className="max-w-lg text-xs text-[#94897E]">
                Add or drop WAV, MP3, OGG, or FLAC sounds, trim them in-app, and pick a hotkey with {copy.modifiers}.
              </p>
              <button
                type="button"
                onClick={() => void handlePickSound()}
                className="mt-2 inline-flex items-center gap-1.5 rounded-full bg-[#E6C29F] px-4 py-1.5 text-xs font-semibold text-[#0A0908] hover:bg-[#F0D2B4]"
              >
                <IconPlus className="h-3.5 w-3.5" />
                <span>Add sound</span>
              </button>
            </div>
          ) : (
            <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
              {settings.soundboardSlots.map((slot) => {
                const isCapturing = capturingTarget === slot.id;
                const isPlaying = Boolean(playingSlotIds[slot.id]);
                const slotErr = slotErrors[slot.id] ?? null;
                const isConfirmingDelete = confirmDeleteId === slot.id;
                const isEditingName = editingNameId === slot.id;
                const fileName = extractFileName(slot.file);
                const durationLabel = formatSlotDuration(slot);
                const isTrimmed =
                  (slot.trimStartMs ?? 0) > 0 ||
                  (slot.trimEndMs !== null &&
                    slot.trimEndMs !== undefined &&
                    (slot.durationMs == null || slot.trimEndMs < slot.durationMs));

                return (
                  <div
                    key={slot.id}
                    className={`flex flex-col justify-between gap-3 rounded-[10px] border bg-[#0D0B0A] p-3.5 transition-colors ${
                      slotErr
                        ? "border-[#FF6B6F]/70"
                        : isPlaying
                          ? "border-[#E6C29F]"
                          : "border-[#282320] hover:border-[#6E655E]"
                    }`}
                  >
                    <div className="flex flex-col gap-2">
                      {/* Name + Hotkey row */}
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0 flex-1">
                          {isEditingName ? (
                            <input
                              type="text"
                              autoFocus
                              value={editingNameValue}
                              onChange={(e) => setEditingNameValue(e.target.value)}
                              onBlur={() => void handleCommitSlotName(slot)}
                              onKeyDown={(e) => {
                                if (e.key === "Enter") {
                                  void handleCommitSlotName(slot);
                                } else if (e.key === "Escape") {
                                  setEditingNameId(null);
                                }
                              }}
                              className="w-full rounded-[6px] border border-[#E6C29F] bg-[#0A0908] px-2 py-0.5 text-xs font-medium text-[#F3ECE4] focus:outline-none"
                            />
                          ) : (
                            <button
                              type="button"
                              title="Click to rename sound"
                              onClick={() => {
                                setEditingNameId(slot.id);
                                setEditingNameValue(slot.name);
                              }}
                              className="max-w-full truncate text-left text-sm font-medium text-[#F3ECE4] hover:text-[#E6C29F]"
                            >
                              {slot.name}
                            </button>
                          )}
                          <div className="mt-0.5 flex items-center gap-2 min-w-0">
                            <span
                              className="truncate font-mono text-[11px] text-[#94897E]"
                              title={slot.file}
                            >
                              {fileName}
                            </span>
                            {durationLabel && (
                              <span
                                className={`shrink-0 rounded-[4px] border px-1.5 py-0.2 font-mono text-[10px] tabular-nums ${
                                  isTrimmed
                                    ? "border-[#E6C29F]/40 bg-[#241D15] text-[#E6C29F]"
                                    : "border-[#282320] bg-[#12100E] text-[#94897E]"
                                }`}
                                title={isTrimmed ? "Trimmed / Total duration" : "Sound duration"}
                              >
                                {durationLabel}
                              </span>
                            )}
                          </div>
                        </div>

                        <HotkeyField
                          value={slot.hotkey}
                          placeholder="Set hotkey"
                          capturing={isCapturing}
                          hasError={Boolean(slotErr)}
                          allowClear
                          capturingLabel="Press key..."
                          ariaLabel={`Hotkey for ${slot.name}`}
                          title={`Click to set hotkey with ${copy.modifiers} (Backspace to clear, Esc to cancel)`}
                          className="shrink-0 px-2.5 py-1 text-[11px]"
                          onToggleCapture={() => {
                            setSlotError(slot.id, null);
                            setCapturingTarget(isCapturing ? null : slot.id);
                          }}
                          onCancel={() => {
                            setCapturingTarget(null);
                          }}
                          onMissingModifier={() => {
                            setSlotError(slot.id, MISSING_MODIFIER_ERROR);
                            setCapturingTarget(null);
                          }}
                          onClear={() => void handleClearSlotHotkey(slot)}
                          onCapture={(combo) => void handleAssignSlotHotkey(slot, combo)}
                        />
                      </div>

                      {slotErr && (
                        <div
                          role="alert"
                          className="rounded-[7px] border border-[#FF6B6F]/60 bg-[#241112] px-2.5 py-1.5 text-[11px] leading-snug text-[#FF6B6F]"
                        >
                          {slotErr}
                        </div>
                      )}

                      {/* Per-slot volume */}
                      <label className="flex flex-col gap-1 text-[11px]">
                        <div className="flex items-center justify-between">
                          <span className="text-[#94897E]">Volume</span>
                          <span className="font-mono tabular-nums text-[#E6C29F]">
                            {slot.volume}%
                          </span>
                        </div>
                        <input
                          type="range"
                          min={0}
                          max={100}
                          step={1}
                          value={slot.volume}
                          style={{ "--range-pct": `${slot.volume}%` } as CSSProperties}
                          onChange={(e) =>
                            void handleSlotVolume(slot, Number(e.target.value))
                          }
                          className="kage-range w-full"
                        />
                      </label>
                    </div>

                    {/* Play, Trim & Delete Actions */}
                    <div className="flex items-center gap-2 pt-1">
                      <button
                        type="button"
                        onClick={() => void handlePlaySlot(slot)}
                        className={`inline-flex flex-1 items-center justify-center gap-1.5 rounded-[7px] border px-3 py-1.5 text-xs font-medium transition-colors ${
                          isPlaying
                            ? "border-[#E6C29F] bg-[#241D15] text-[#E6C29F]"
                            : "border-[#6E655E] bg-[#1A1715] text-[#F3ECE4] hover:border-[#E6C29F]"
                        }`}
                      >
                        <IconPlay className="h-3.5 w-3.5" />
                        <span>{isPlaying ? "Playing..." : "Play"}</span>
                      </button>

                      <button
                        type="button"
                        onClick={() => setTrimSlotId(slot.id)}
                        aria-label={`Trim ${slot.name}`}
                        title="Trim sound"
                        className={`inline-flex items-center gap-1 rounded-[7px] border px-2.5 py-1.5 text-xs transition-colors ${
                          isTrimmed
                            ? "border-[#E6C29F]/60 bg-[#241D15] text-[#E6C29F] hover:border-[#E6C29F]"
                            : "border-[#282320] bg-[#12100E] text-[#B5AA9F] hover:border-[#E6C29F] hover:text-[#F3ECE4]"
                        }`}
                      >
                        <IconScissors className="h-3.5 w-3.5" />
                        <span>Trim</span>
                      </button>

                      {!isConfirmingDelete ? (
                        <button
                          type="button"
                          onClick={() => setConfirmDeleteId(slot.id)}
                          aria-label={`Delete ${slot.name}`}
                          className="inline-flex items-center gap-1 rounded-[7px] border border-[#282320] bg-[#12100E] px-2.5 py-1.5 text-xs text-[#94897E] hover:border-[#FF6B6F]/60 hover:text-[#FF6B6F]"
                        >
                          <IconTrash className="h-3.5 w-3.5" />
                          <span>Delete</span>
                        </button>
                      ) : (
                        <div className="inline-flex items-center gap-1">
                          <button
                            type="button"
                            onClick={() => void handleDeleteSlot(slot)}
                            className="rounded-[7px] bg-[#C92A32] px-2.5 py-1.5 text-xs font-semibold text-white hover:bg-[#D9363E]"
                          >
                            Confirm
                          </button>
                          <button
                            type="button"
                            onClick={() => setConfirmDeleteId(null)}
                            className="rounded-[7px] border border-[#6E655E] bg-[#12100E] px-2 py-1.5 text-xs text-[#B5AA9F] hover:text-[#F3ECE4]"
                          >
                            Cancel
                          </button>
                        </div>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </section>

      {trimSlotId && (() => {
        const trimSlot = settings.soundboardSlots.find((s) => s.id === trimSlotId);
        if (!trimSlot) return null;
        return (
          <SoundTrimModal
            slot={trimSlot}
            onClose={() => setTrimSlotId(null)}
            onSaved={(next) => onSettingsChange(next)}
            onToast={onToast}
          />
        );
      })()}
    </div>
  );
}
