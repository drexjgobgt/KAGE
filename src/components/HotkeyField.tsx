import type React from "react";
import { formatHotkeyLabel, isMacPlatform } from "../lib/platform";

export type KeyCaptureResult =
  | { kind: "combo"; value: string }
  | { kind: "missing-modifier" }
  | { kind: "modifier-only" };

export function parseKeyEvent(e: React.KeyboardEvent): KeyCaptureResult {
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

interface HotkeyFieldProps {
  value: string | null;
  placeholder?: string;
  capturing: boolean;
  hasError?: boolean;
  mac?: boolean;
  capturingLabel?: string;
  allowClear?: boolean;
  className?: string;
  ariaLabel?: string;
  title?: string;
  onToggleCapture: () => void;
  onCancel: () => void;
  onCapture: (combo: string) => void;
  onMissingModifier: () => void;
  onClear?: () => void;
}

export function HotkeyField({
  value,
  placeholder = "Set hotkey",
  capturing,
  hasError = false,
  mac = isMacPlatform(),
  capturingLabel = "Press modifier + key (Esc to cancel)",
  allowClear = false,
  className = "",
  ariaLabel,
  title,
  onToggleCapture,
  onCancel,
  onCapture,
  onMissingModifier,
  onClear,
}: HotkeyFieldProps) {
  return (
    <button
      type="button"
      aria-label={ariaLabel}
      title={title}
      onClick={onToggleCapture}
      onKeyDown={(e) => {
        if (!capturing) return;
        e.preventDefault();
        e.stopPropagation();
        if (e.key === "Escape") {
          onCancel();
          return;
        }
        if (
          allowClear &&
          onClear &&
          (e.key === "Backspace" || e.key === "Delete") &&
          !e.ctrlKey &&
          !e.altKey &&
          !e.shiftKey &&
          !e.metaKey
        ) {
          onClear();
          return;
        }
        const parsed = parseKeyEvent(e);
        if (parsed.kind === "modifier-only") return;
        if (parsed.kind === "missing-modifier") {
          onMissingModifier();
          return;
        }
        onCapture(parsed.value);
      }}
      className={`rounded-[8px] border px-3 py-1.5 font-mono text-xs font-semibold transition-colors ${
        capturing
          ? "border-[#E6C29F] bg-[#241D15] text-[#E6C29F]"
          : hasError
            ? "border-[#FF6B6F]/70 bg-[#241112] text-[#FF6B6F]"
            : "border-[#6E655E] bg-[#1A1715] text-[#F3ECE4] hover:border-[#E6C29F]"
      } ${className}`}
    >
      {capturing
        ? capturingLabel
        : value
          ? formatHotkeyLabel(value, mac)
          : placeholder}
    </button>
  );
}
