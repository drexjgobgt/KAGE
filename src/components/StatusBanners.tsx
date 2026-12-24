import type { IgpuRecommendation, PendingRestartInfo } from "../lib/configState";
import { IconRefresh, IconShield } from "./Icons";

export function RestartEngineBanner({
  pendingRestart,
  liveSummary,
  busy,
  onRestartEngine,
}: {
  pendingRestart: PendingRestartInfo;
  liveSummary?: string;
  busy: boolean;
  onRestartEngine: () => void;
}) {
  if (!pendingRestart.needsRestart) return null;

  return (
    <div
      role="status"
      className="flex flex-wrap items-center justify-between gap-3 rounded-[12px] border border-[#F5B971]/60 bg-[#1B1610] px-4 py-3 text-xs"
    >
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
          <span className="font-semibold text-[#F5B971]">Restart Engine to apply changes:</span>
          <span className="text-[#F3ECE4]">{pendingRestart.reasons.join(", ")}.</span>
        </div>
        {liveSummary && (
          <div className="mt-0.5 font-mono text-[11px] tabular-nums text-[#B5AA9F]">
            Live right now: {liveSummary}
          </div>
        )}
      </div>
      <button
        type="button"
        disabled={busy}
        title={busy ? "Wait for the current engine action to finish" : "Restart the capture engine so pending settings take effect"}
        onClick={onRestartEngine}
        className="inline-flex shrink-0 items-center gap-1.5 rounded-full bg-[#E6C29F] px-3.5 py-1.5 text-xs font-semibold text-[#0A0908] hover:bg-[#F0D2B4] disabled:opacity-50"
      >
        <IconRefresh className="h-3.5 w-3.5" />
        <span>Restart Engine</span>
      </button>
    </div>
  );
}

export function CpuEncoderBanner({ show }: { show: boolean }) {
  if (!show) return null;

  return (
    <div
      role="alert"
      className="flex items-start gap-2.5 rounded-[12px] border border-[#F5B971]/60 bg-[#1B1610] px-4 py-3 text-xs"
    >
      <div className="mt-0.5 grid h-7 w-7 shrink-0 place-items-center rounded-[7px] border border-[#F5B971]/45 bg-[#15110C] text-[#F5B971]">
        <IconShield className="h-3.5 w-3.5" />
      </div>
      <div className="min-w-0">
        <div className="font-semibold text-[#F3ECE4]">
          Your CPU is encoding the video, so games may run slower
        </div>
        <div className="mt-0.5 text-[11px] text-[#B5AA9F]">
          KAGE found no working video encoder on any GPU. Update your graphics driver, then restart
          the engine. Until then, a lower frame rate and Game Mode reduce the load.
        </div>
      </div>
    </div>
  );
}

export function IgpuGameModeBanner({
  recommendation,
  busy,
  onEnableGameMode,
}: {
  recommendation: IgpuRecommendation;
  busy: boolean;
  onEnableGameMode: () => void;
}) {
  if (!recommendation.show) return null;

  return (
    <div
      role="status"
      className="flex flex-wrap items-center justify-between gap-3 rounded-[12px] border border-[#F5B971]/55 bg-[#1B1610] px-4 py-3 text-xs"
    >
      <div className="flex min-w-0 flex-1 items-start gap-2.5">
        <div className="mt-0.5 grid h-7 w-7 shrink-0 place-items-center rounded-[7px] border border-[#F5B971]/45 bg-[#15110C] text-[#F5B971]">
          <IconShield className="h-3.5 w-3.5" />
        </div>
        <div className="min-w-0">
          <div className="font-semibold text-[#F3ECE4]">
            Integrated GPU detected: turn on Game Mode to reduce FPS impact in games
          </div>
          <div className="mt-0.5 text-[11px] text-[#B5AA9F]">
            {recommendation.adapterName
              ? `Detected ${recommendation.adapterName}. Game Mode caps capture to 720p at 30 fps (6 Mbps) on integrated graphics.`
              : "Game Mode caps capture to 720p at 30 fps (6 Mbps) on integrated graphics."}
          </div>
        </div>
      </div>
      <button
        type="button"
        disabled={busy}
        title="Enable Game Mode to cap capture resolution and frame rate on integrated graphics"
        onClick={onEnableGameMode}
        className="inline-flex shrink-0 items-center gap-1.5 rounded-full bg-[#E6C29F] px-3.5 py-1.5 text-xs font-semibold text-[#0A0908] hover:bg-[#F0D2B4] disabled:opacity-50"
      >
        <span>Turn On Game Mode</span>
      </button>
    </div>
  );
}
