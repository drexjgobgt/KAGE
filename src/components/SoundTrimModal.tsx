import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { kage } from "../lib/bridge";
import {
  MIN_TRIM_SPAN_MS,
  clampTrimSelection,
  extractFileName,
  formatMsTimecode,
} from "../lib/soundboardState";
import type { AppSettings, SoundSlot } from "../lib/types";
import {
  IconClose,
  IconPlay,
  IconRefresh,
  IconScissors,
  IconStopSquare,
} from "./Icons";

interface SoundTrimModalProps {
  slot: SoundSlot;
  onClose: () => void;
  onSaved: (next: AppSettings) => void;
  onToast: (kind: "ok" | "err" | "warn" | "info", title: string, detail?: string) => void;
}

type DragHandle = "start" | "end";

const WAVEFORM_BINS = 400;
const MIN_GAP_MS = MIN_TRIM_SPAN_MS + 1;

export function SoundTrimModal({
  slot,
  onClose,
  onSaved,
  onToast,
}: SoundTrimModalProps) {
  const trackRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const activeDragRef = useRef<DragHandle | null>(null);
  const previewTimerRef = useRef<number | null>(null);
  const rafRef = useRef<number | null>(null);
  const previewStartedAtRef = useRef<number>(0);
  const previewSpanMsRef = useRef<number>(0);
  const previewStartMsRef = useRef<number>(0);
  const previewingRef = useRef<boolean>(false);

  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [peaks, setPeaks] = useState<number[]>([]);
  const [durationMs, setDurationMs] = useState<number>(slot.durationMs ?? 0);
  const [startMs, setStartMs] = useState<number>(slot.trimStartMs ?? 0);
  const [endMs, setEndMs] = useState<number>(slot.trimEndMs ?? slot.durationMs ?? 0);
  const [startSecDraft, setStartSecDraft] = useState<string>(
    ((slot.trimStartMs ?? 0) / 1000).toFixed(3),
  );
  const [endSecDraft, setEndSecDraft] = useState<string>(
    ((slot.trimEndMs ?? slot.durationMs ?? 0) / 1000).toFixed(3),
  );
  const [previewing, setPreviewing] = useState(false);
  const [playheadMs, setPlayheadMs] = useState<number | null>(null);
  const [saving, setSaving] = useState(false);
  const [canvasWidth, setCanvasWidth] = useState(0);

  const stopPreview = useCallback(async (sendStop = true) => {
    if (previewTimerRef.current !== null) {
      window.clearTimeout(previewTimerRef.current);
      previewTimerRef.current = null;
    }
    if (rafRef.current !== null) {
      window.cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    const wasPlaying = previewingRef.current;
    previewingRef.current = false;
    setPreviewing(false);
    setPlayheadMs(null);
    if (sendStop && wasPlaying) {
      try {
        await kage.soundboard.stopAll();
      } catch {
        /* ignore stop errors */
      }
    }
  }, []);

  // Load waveform peaks on mount / slot change
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setLoadError(null);

    void kage.soundboard
      .getWaveform(slot.id, WAVEFORM_BINS)
      .then((wf) => {
        if (cancelled) return;
        const dur = Math.max(1, wf.durationMs);
        const initStart = slot.trimStartMs ?? 0;
        const initEnd = slot.trimEndMs ?? dur;
        const clamped = clampTrimSelection(initStart, initEnd, dur);
        setPeaks(wf.peaks);
        setDurationMs(dur);
        setStartMs(clamped.startMs);
        setEndMs(clamped.endMs);
        setStartSecDraft((clamped.startMs / 1000).toFixed(3));
        setEndSecDraft((clamped.endMs / 1000).toFixed(3));
      })
      .catch((e) => {
        if (cancelled) return;
        setLoadError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [slot.id, slot.trimStartMs, slot.trimEndMs]);

  // Stop any preview and clean up timers/rAF on unmount
  useEffect(() => {
    return () => {
      if (previewTimerRef.current !== null) {
        window.clearTimeout(previewTimerRef.current);
        previewTimerRef.current = null;
      }
      if (rafRef.current !== null) {
        window.cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
      if (previewingRef.current) {
        previewingRef.current = false;
        void kage.soundboard.stopAll().catch(() => {});
      }
    };
  }, []);

  // Track canvas container width via ResizeObserver
  useEffect(() => {
    const el = trackRef.current;
    if (!el) return;
    setCanvasWidth(el.clientWidth);
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        setCanvasWidth(Math.round(entry.contentRect.width));
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [loading]);

  // Draw waveform canvas whenever peaks, selection, playhead, or size changes
  useEffect(() => {
    const canvas = canvasRef.current;
    const container = trackRef.current;
    if (!canvas || !container || peaks.length === 0 || durationMs <= 0) return;

    const cssWidth = Math.max(1, container.clientWidth);
    const cssHeight = Math.max(1, container.clientHeight);
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const targetW = Math.round(cssWidth * dpr);
    const targetH = Math.round(cssHeight * dpr);
    if (canvas.width !== targetW || canvas.height !== targetH) {
      canvas.width = targetW;
      canvas.height = targetH;
    }

    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    ctx.save();
    ctx.scale(dpr, dpr);

    // Dark surface background
    ctx.fillStyle = "#0A0908";
    ctx.fillRect(0, 0, cssWidth, cssHeight);

    const startX = (startMs / durationMs) * cssWidth;
    const endX = (endMs / durationMs) * cssWidth;

    // Subtle highlighted region fill
    ctx.fillStyle = "rgba(230, 194, 159, 0.10)";
    ctx.fillRect(startX, 0, Math.max(1, endX - startX), cssHeight);

    // Center zero line
    const midY = cssHeight / 2;
    ctx.strokeStyle = "rgba(110, 101, 94, 0.25)";
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(0, midY);
    ctx.lineTo(cssWidth, midY);
    ctx.stroke();

    // Waveform peak bars
    const count = peaks.length;
    const step = cssWidth / count;
    const barW = Math.max(1, step * 0.72);
    const maxAmp = (cssHeight - 16) / 2;

    for (let i = 0; i < count; i += 1) {
      const x = i * step + (step - barW) * 0.5;
      const centerX = x + barW * 0.5;
      const inSelection = centerX >= startX && centerX <= endX;
      const amp = Math.max(2, peaks[i] * maxAmp);
      ctx.fillStyle = inSelection ? "#E6C29F" : "#443C36";
      ctx.fillRect(x, midY - amp, barW, amp * 2);
    }

    // Dimmed overlays outside selection
    ctx.fillStyle = "rgba(10, 9, 8, 0.52)";
    if (startX > 0) ctx.fillRect(0, 0, startX, cssHeight);
    if (endX < cssWidth) ctx.fillRect(endX, 0, cssWidth - endX, cssHeight);

    // Top & bottom gold border on active selection
    ctx.fillStyle = "#E6C29F";
    ctx.fillRect(startX, 0, Math.max(1, endX - startX), 2);
    ctx.fillRect(startX, cssHeight - 2, Math.max(1, endX - startX), 2);

    // Preview playhead line
    if (playheadMs !== null && durationMs > 0) {
      const px = Math.min(cssWidth, Math.max(0, (playheadMs / durationMs) * cssWidth));
      ctx.fillStyle = "#F3ECE4";
      ctx.fillRect(px - 1, 0, 2, cssHeight);
    }

    ctx.restore();
  }, [peaks, durationMs, startMs, endMs, playheadMs, canvasWidth]);

  const applyStartMs = useCallback(
    (next: number) => {
      if (durationMs <= 0) return;
      const maxStart = Math.max(0, endMs - Math.min(durationMs, MIN_GAP_MS));
      const clamped = Math.max(0, Math.min(Math.round(next), maxStart));
      setStartMs(clamped);
      setStartSecDraft((clamped / 1000).toFixed(3));
    },
    [durationMs, endMs],
  );

  const applyEndMs = useCallback(
    (next: number) => {
      if (durationMs <= 0) return;
      const minEnd = Math.min(durationMs, startMs + MIN_GAP_MS);
      const clamped = Math.max(minEnd, Math.min(Math.round(next), durationMs));
      setEndMs(clamped);
      setEndSecDraft((clamped / 1000).toFixed(3));
    },
    [durationMs, startMs],
  );

  const togglePreview = useCallback(async () => {
    if (loading || loadError || durationMs <= 0) return;
    if (previewingRef.current) {
      await stopPreview(true);
      return;
    }
    const span = endMs - startMs;
    if (span <= MIN_TRIM_SPAN_MS) {
      onToast("warn", "Selection too short", "Select more than 50 ms to preview.");
      return;
    }
    try {
      await kage.soundboard.preview(slot.id, startMs, endMs);
      previewingRef.current = true;
      previewStartedAtRef.current = performance.now();
      previewStartMsRef.current = startMs;
      previewSpanMsRef.current = span;
      setPreviewing(true);
      setPlayheadMs(startMs);

      const tick = () => {
        if (!previewingRef.current) return;
        const elapsed = performance.now() - previewStartedAtRef.current;
        if (elapsed >= previewSpanMsRef.current) {
          void stopPreview(false);
          return;
        }
        setPlayheadMs(previewStartMsRef.current + elapsed);
        rafRef.current = window.requestAnimationFrame(tick);
      };
      rafRef.current = window.requestAnimationFrame(tick);

      previewTimerRef.current = window.setTimeout(() => {
        void stopPreview(false);
      }, span + 80);
    } catch (e) {
      previewingRef.current = false;
      setPreviewing(false);
      setPlayheadMs(null);
      onToast("err", "Preview failed", e instanceof Error ? e.message : String(e));
    }
  }, [durationMs, endMs, loadError, loading, onToast, slot.id, startMs, stopPreview]);

  const handleClose = useCallback(() => {
    void stopPreview(true);
    onClose();
  }, [onClose, stopPreview]);

  // Keyboard shortcuts: Space toggles preview, Esc closes
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        handleClose();
        return;
      }
      const target = e.target as HTMLElement | null;
      if (target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) {
        return;
      }
      if (e.key === " ") {
        e.preventDefault();
        void togglePreview();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleClose, togglePreview]);

  const clientXToMs = useCallback(
    (clientX: number): number => {
      const el = trackRef.current;
      if (!el || durationMs <= 0) return 0;
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0) return 0;
      const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
      return Math.round(ratio * durationMs);
    },
    [durationMs],
  );

  const handlePointerMove = (clientX: number) => {
    const handle = activeDragRef.current;
    if (!handle) return;
    const ms = clientXToMs(clientX);
    if (handle === "start") applyStartMs(ms);
    else applyEndMs(ms);
  };

  const handleReset = () => {
    if (durationMs <= 0) return;
    void stopPreview(true);
    setStartMs(0);
    setEndMs(durationMs);
    setStartSecDraft("0.000");
    setEndSecDraft((durationMs / 1000).toFixed(3));
  };

  const handleCommitStartDraft = () => {
    const parsed = Number(startSecDraft);
    if (Number.isFinite(parsed) && parsed >= 0) {
      applyStartMs(Math.round(parsed * 1000));
    } else {
      setStartSecDraft((startMs / 1000).toFixed(3));
    }
  };

  const handleCommitEndDraft = () => {
    const parsed = Number(endSecDraft);
    if (Number.isFinite(parsed) && parsed >= 0) {
      applyEndMs(Math.round(parsed * 1000));
    } else {
      setEndSecDraft((endMs / 1000).toFixed(3));
    }
  };

  const handleSave = async () => {
    if (saving || durationMs <= 0) return;
    await stopPreview(true);
    setSaving(true);
    try {
      const isFullEnd = endMs >= durationMs;
      const next = await kage.soundboard.updateSlot(slot.id, {
        trimStartMs: startMs,
        trimEndMs: isFullEnd ? null : endMs,
      });
      onSaved(next);
      onToast(
        "ok",
        "Trim saved",
        `${slot.name} (${formatMsTimecode(Math.max(0, endMs - startMs))})`,
      );
      onClose();
    } catch (e) {
      onToast("err", "Could not save trim", e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  const selectionMs = useMemo(() => Math.max(0, endMs - startMs), [endMs, startMs]);
  const startPct = durationMs > 0 ? Math.min(100, Math.max(0, (startMs / durationMs) * 100)) : 0;
  const endPct = durationMs > 0 ? Math.min(100, Math.max(0, (endMs / durationMs) * 100)) : 100;
  const isUntrimmed = startMs === 0 && endMs >= durationMs;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="kage-sound-trim-heading"
      className="fixed inset-0 z-50 flex items-center justify-center bg-[#0A0908]/80 backdrop-blur-md p-4 animate-pop"
      onClick={(e) => {
        if (e.target === e.currentTarget) handleClose();
      }}
    >
      <div className="bezel-outer w-full max-w-2xl">
        <div className="bezel-inner flex flex-col overflow-hidden">
          {/* Header */}
          <div className="flex items-center justify-between gap-3 border-b border-[#282320] px-5 py-3.5">
            <div className="flex min-w-0 items-center gap-2.5">
              <span className="grid h-8 w-8 shrink-0 place-items-center rounded-[8px] border border-[#E6C29F]/40 bg-[#241D15] text-[#E6C29F]">
                <IconScissors className="h-4 w-4" />
              </span>
              <div className="min-w-0">
                <h2
                  id="kage-sound-trim-heading"
                  className="truncate font-display text-2xl leading-none text-[#F3ECE4]"
                >
                  Trim Sound · {slot.name}
                </h2>
                <div className="mt-1 truncate font-mono text-[11px] text-[#94897E]">
                  {extractFileName(slot.file)} · Non-destructive trim with 5 ms edge fades
                </div>
              </div>
            </div>
            <button
              type="button"
              onClick={handleClose}
              title="Close (Esc)"
              aria-label="Close trim panel"
              className="grid h-8 w-8 shrink-0 place-items-center rounded-[8px] border border-[#6E655E] bg-[#1A1715] text-[#B5AA9F] hover:border-[#E6C29F] hover:text-[#F3ECE4]"
            >
              <IconClose />
            </button>
          </div>

          {/* Body */}
          <div className="flex flex-col gap-4 p-5">
            {loading ? (
              <div className="flex h-36 flex-col items-center justify-center gap-2 rounded-[10px] border border-[#282320] bg-[#0A0908] text-xs text-[#94897E]">
                <span className="font-mono text-[#E6C29F]">Analyzing waveform…</span>
                <span>Streaming audio peaks without loading the full file into RAM.</span>
              </div>
            ) : loadError ? (
              <div
                role="alert"
                className="rounded-[10px] border border-[#FF6B6F]/60 bg-[#241112] p-4 text-xs text-[#FF6B6F]"
              >
                {loadError}
              </div>
            ) : (
              <>
                {/* Timecode Readouts */}
                <div className="flex flex-wrap items-center justify-between gap-2 font-mono text-xs tabular-nums">
                  <span className="text-[#B5AA9F]">
                    Start <strong className="text-[#F3ECE4]">{formatMsTimecode(startMs)}</strong>
                  </span>
                  <span className="rounded-[6px] border border-[#E6C29F]/40 bg-[#241D15] px-2.5 py-0.5 text-[#E6C29F]">
                    Selected {formatMsTimecode(selectionMs)}
                  </span>
                  <span className="text-[#B5AA9F]">
                    End <strong className="text-[#F3ECE4]">{formatMsTimecode(endMs)}</strong>
                  </span>
                  <span className="text-[#94897E]">Total {formatMsTimecode(durationMs)}</span>
                </div>

                {/* Interactive Waveform Canvas + Handles */}
                <div
                  ref={trackRef}
                  role="group"
                  aria-label="Sound trim waveform"
                  onPointerDown={(e) => {
                    if ((e.target as HTMLElement).dataset.handle) return;
                    if (previewingRef.current) void stopPreview(true);
                    const ms = clientXToMs(e.clientX);
                    const closer: DragHandle =
                      Math.abs(ms - startMs) <= Math.abs(ms - endMs) ? "start" : "end";
                    activeDragRef.current = closer;
                    e.currentTarget.setPointerCapture(e.pointerId);
                    if (closer === "start") applyStartMs(ms);
                    else applyEndMs(ms);
                  }}
                  onPointerMove={(e) => {
                    if (activeDragRef.current) handlePointerMove(e.clientX);
                  }}
                  onPointerUp={() => {
                    activeDragRef.current = null;
                  }}
                  onPointerCancel={() => {
                    activeDragRef.current = null;
                  }}
                  className="relative h-32 w-full cursor-pointer select-none overflow-hidden rounded-[10px] border border-[#6E655E] bg-[#0A0908] touch-none"
                >
                  <canvas
                    ref={canvasRef}
                    className="pointer-events-none block h-full w-full"
                  />

                  {/* Start Handle */}
                  <div
                    data-handle="start"
                    role="slider"
                    tabIndex={0}
                    aria-label="Trim start"
                    aria-valuemin={0}
                    aria-valuemax={Math.max(0, endMs - MIN_GAP_MS)}
                    aria-valuenow={startMs}
                    aria-valuetext={formatMsTimecode(startMs)}
                    onPointerDown={(e) => {
                      e.stopPropagation();
                      if (previewingRef.current) void stopPreview(true);
                      activeDragRef.current = "start";
                      e.currentTarget.setPointerCapture(e.pointerId);
                    }}
                    onPointerMove={(e) => {
                      if (activeDragRef.current === "start") {
                        e.stopPropagation();
                        handlePointerMove(e.clientX);
                      }
                    }}
                    onPointerUp={(e) => {
                      if (activeDragRef.current === "start") {
                        e.stopPropagation();
                        activeDragRef.current = null;
                      }
                    }}
                    onKeyDown={(e) => {
                      const step = e.shiftKey ? 10 : 100;
                      if (e.key === "ArrowLeft") {
                        e.preventDefault();
                        applyStartMs(startMs - step);
                      } else if (e.key === "ArrowRight") {
                        e.preventDefault();
                        applyStartMs(startMs + step);
                      }
                    }}
                    style={{ left: `calc(${startPct}% - 7px)` }}
                    className="absolute inset-y-0 z-10 flex w-3.5 cursor-ew-resize items-center justify-center focus:outline-none"
                  >
                    <div className="h-full w-0.5 bg-[#E6C29F]" />
                    <div className="absolute flex h-7 w-3 items-center justify-center rounded-[4px] border border-[#0A0908] bg-[#E6C29F] shadow">
                      <span className="h-3 w-0.5 rounded-full bg-[#0A0908]/70" />
                    </div>
                  </div>

                  {/* End Handle */}
                  <div
                    data-handle="end"
                    role="slider"
                    tabIndex={0}
                    aria-label="Trim end"
                    aria-valuemin={Math.min(durationMs, startMs + MIN_GAP_MS)}
                    aria-valuemax={durationMs}
                    aria-valuenow={endMs}
                    aria-valuetext={formatMsTimecode(endMs)}
                    onPointerDown={(e) => {
                      e.stopPropagation();
                      if (previewingRef.current) void stopPreview(true);
                      activeDragRef.current = "end";
                      e.currentTarget.setPointerCapture(e.pointerId);
                    }}
                    onPointerMove={(e) => {
                      if (activeDragRef.current === "end") {
                        e.stopPropagation();
                        handlePointerMove(e.clientX);
                      }
                    }}
                    onPointerUp={(e) => {
                      if (activeDragRef.current === "end") {
                        e.stopPropagation();
                        activeDragRef.current = null;
                      }
                    }}
                    onKeyDown={(e) => {
                      const step = e.shiftKey ? 10 : 100;
                      if (e.key === "ArrowLeft") {
                        e.preventDefault();
                        applyEndMs(endMs - step);
                      } else if (e.key === "ArrowRight") {
                        e.preventDefault();
                        applyEndMs(endMs + step);
                      }
                    }}
                    style={{ left: `calc(${endPct}% - 7px)` }}
                    className="absolute inset-y-0 z-10 flex w-3.5 cursor-ew-resize items-center justify-center focus:outline-none"
                  >
                    <div className="h-full w-0.5 bg-[#E6C29F]" />
                    <div className="absolute flex h-7 w-3 items-center justify-center rounded-[4px] border border-[#0A0908] bg-[#E6C29F] shadow">
                      <span className="h-3 w-0.5 rounded-full bg-[#0A0908]/70" />
                    </div>
                  </div>
                </div>

                {/* Numeric Start / End Inputs */}
                <div className="grid grid-cols-2 gap-3">
                  <label className="flex flex-col gap-1 rounded-[8px] border border-[#282320] bg-[#0D0B0A] px-3 py-2 text-xs">
                    <div className="flex items-center justify-between font-mono text-[10px] uppercase tracking-[0.08em] text-[#94897E]">
                      <span>Start (seconds)</span>
                      <span className="text-[#E6C29F]">{formatMsTimecode(startMs)}</span>
                    </div>
                    <input
                      type="number"
                      min={0}
                      max={Number((Math.max(0, endMs - MIN_GAP_MS) / 1000).toFixed(3))}
                      step={0.05}
                      value={startSecDraft}
                      onChange={(e) => {
                        setStartSecDraft(e.target.value);
                        const v = Number(e.target.value);
                        if (Number.isFinite(v) && v >= 0) {
                          const maxStart = Math.max(0, endMs - Math.min(durationMs, MIN_GAP_MS));
                          const clamped = Math.max(0, Math.min(Math.round(v * 1000), maxStart));
                          setStartMs(clamped);
                        }
                      }}
                      onBlur={handleCommitStartDraft}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") handleCommitStartDraft();
                      }}
                      className="mt-0.5 w-full rounded-[6px] border border-[#6E655E] bg-[#0A0908] px-2.5 py-1 font-mono text-xs tabular-nums text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
                    />
                  </label>

                  <label className="flex flex-col gap-1 rounded-[8px] border border-[#282320] bg-[#0D0B0A] px-3 py-2 text-xs">
                    <div className="flex items-center justify-between font-mono text-[10px] uppercase tracking-[0.08em] text-[#94897E]">
                      <span>End (seconds)</span>
                      <span className="text-[#E6C29F]">{formatMsTimecode(endMs)}</span>
                    </div>
                    <input
                      type="number"
                      min={Number((Math.min(durationMs, startMs + MIN_GAP_MS) / 1000).toFixed(3))}
                      max={Number((durationMs / 1000).toFixed(3))}
                      step={0.05}
                      value={endSecDraft}
                      onChange={(e) => {
                        setEndSecDraft(e.target.value);
                        const v = Number(e.target.value);
                        if (Number.isFinite(v) && v >= 0) {
                          const minEnd = Math.min(durationMs, startMs + MIN_GAP_MS);
                          const clamped = Math.max(
                            minEnd,
                            Math.min(Math.round(v * 1000), durationMs),
                          );
                          setEndMs(clamped);
                        }
                      }}
                      onBlur={handleCommitEndDraft}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") handleCommitEndDraft();
                      }}
                      className="mt-0.5 w-full rounded-[6px] border border-[#6E655E] bg-[#0A0908] px-2.5 py-1 font-mono text-xs tabular-nums text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
                    />
                  </label>
                </div>
              </>
            )}

            {/* Footer Actions */}
            <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[#282320] pt-3">
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  disabled={loading || Boolean(loadError)}
                  onClick={() => void togglePreview()}
                  className={`inline-flex items-center gap-1.5 rounded-[8px] border px-3.5 py-1.5 text-xs font-medium transition-colors disabled:opacity-50 ${
                    previewing
                      ? "border-[#FF6B6F]/70 bg-[#241112] text-[#FF6B6F]"
                      : "border-[#E6C29F]/70 bg-[#241D15] text-[#E6C29F] hover:border-[#E6C29F]"
                  }`}
                >
                  {previewing ? (
                    <>
                      <IconStopSquare className="h-3.5 w-3.5" />
                      <span>Stop</span>
                    </>
                  ) : (
                    <>
                      <IconPlay className="h-3.5 w-3.5" />
                      <span>Preview</span>
                    </>
                  )}
                  <span className="ml-1 rounded border border-current/30 px-1 py-0.2 font-mono text-[10px] opacity-80">
                    Space
                  </span>
                </button>

                <button
                  type="button"
                  disabled={loading || Boolean(loadError) || isUntrimmed}
                  onClick={handleReset}
                  className="inline-flex items-center gap-1.5 rounded-[8px] border border-[#6E655E] bg-[#12100E] px-3 py-1.5 text-xs text-[#B5AA9F] hover:border-[#E6C29F] hover:text-[#F3ECE4] disabled:opacity-40"
                >
                  <IconRefresh className="h-3.5 w-3.5" />
                  <span>Reset</span>
                </button>
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={handleClose}
                  className="rounded-[8px] border border-[#6E655E] bg-[#12100E] px-3.5 py-1.5 text-xs text-[#B5AA9F] hover:border-[#E6C29F] hover:text-[#F3ECE4]"
                >
                  Cancel
                </button>
                <button
                  type="button"
                  disabled={loading || Boolean(loadError) || saving}
                  onClick={() => void handleSave()}
                  className="rounded-full bg-[#E6C29F] px-4 py-1.5 text-xs font-semibold text-[#0A0908] hover:bg-[#F0D2B4] disabled:opacity-50"
                >
                  {saving ? "Saving…" : "Save"}
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
