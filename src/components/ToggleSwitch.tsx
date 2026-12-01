interface ToggleSwitchProps {
  checked: boolean;
  onChange: (next: boolean) => void;
  ariaLabel: string;
  disabled?: boolean;
  title?: string;
}

/**
 * Accessible tactile switch with explicit ON / OFF pill text so toggle states
 * are immediately unmistakable without squinting at a small checkbox.
 */
export function ToggleSwitch({
  checked,
  onChange,
  ariaLabel,
  disabled = false,
  title,
}: ToggleSwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      title={title}
      onClick={() => onChange(!checked)}
      className={`inline-flex h-7 w-[68px] shrink-0 items-center justify-between rounded-full border px-1.5 font-mono text-[10px] font-semibold tracking-wider transition-colors disabled:opacity-45 ${
        checked
          ? "border-[#4ADE80]/60 bg-[#101A14] text-[#4ADE80]"
          : "border-[#6E655E] bg-[#0D0B0A] text-[#94897E] hover:border-[#E6C29F]"
      }`}
    >
      {checked ? (
        <>
          <span className="pl-1">ON</span>
          <span className="h-4 w-4 rounded-full bg-[#4ADE80]" />
        </>
      ) : (
        <>
          <span className="h-4 w-4 rounded-full bg-[#6E655E]" />
          <span className="pr-1">OFF</span>
        </>
      )}
    </button>
  );
}
