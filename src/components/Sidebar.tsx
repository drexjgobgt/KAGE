import type { ActiveConfigSource } from "../lib/configState";
import { formatBytes } from "../lib/format";
import { isMacPlatform } from "../lib/platform";
import { VENDOR_LABEL, type EngineStats } from "../lib/types";
import {
  IconLibrary,
  IconProfiles,
  IconSettings,
  IconSoundboard,
  IconStudio,
  IconTelemetry,
  KageLogo,
} from "./Icons";

export type AppTab =
  | "studio"
  | "library"
  | "profiles"
  | "soundboard"
  | "telemetry"
  | "settings";

interface SidebarProps {
  tab: AppTab;
  onTabChange: (next: AppTab) => void;
  clipCount: number;
  stats: EngineStats;
  diskFreeBytes: number | null;
  configSource: ActiveConfigSource;
  needsRestart: boolean;
  ecoActive: boolean;
}

const NAV_ITEMS: Array<{
  id: AppTab;
  label: string;
  Icon: typeof IconStudio;
}> = [
  { id: "studio", label: "Studio", Icon: IconStudio },
  { id: "library", label: "Library", Icon: IconLibrary },
  { id: "profiles", label: "Profiles", Icon: IconProfiles },
  { id: "soundboard", label: "Soundboard", Icon: IconSoundboard },
  { id: "telemetry", label: "Telemetry", Icon: IconTelemetry },
  { id: "settings", label: "Settings", Icon: IconSettings },
];

export function Sidebar({
  tab,
  onTabChange,
  clipCount,
  stats,
  diskFreeBytes,
  configSource,
  needsRestart,
  ecoActive,
}: SidebarProps) {
  const mac = isMacPlatform();
  const running = stats.state !== "idle";
  const vendor =
    !running && stats.encoder.vendor === "unavailable"
      ? "Off"
      : (VENDOR_LABEL[stats.encoder.vendor] ?? stats.encoder.codec);

  const liveSpec =
    running && stats.height > 0
      ? `${stats.height}p · ${stats.target_fps}fps · ${(stats.bitrate_kbps / 1000).toFixed(0)} Mbps`
      : running
        ? `${stats.target_fps}fps · ${(stats.bitrate_kbps / 1000).toFixed(0)} Mbps`
        : "Replay Buffer Off";

  return (
    <aside
      className={`flex w-[204px] shrink-0 flex-col justify-between border-r border-[#282320] p-3 ${
        mac ? "kage-sidebar-mac" : "bg-[#0D0B0A]"
      }`}
    >
      <div className="flex flex-col gap-5">
        {/* Brand Identity */}
        <div className="flex items-center gap-2.5 px-1.5 pt-1">
          <KageLogo className="h-8 w-8 shrink-0" />
          <div className="min-w-0">
            <div className="font-display text-[22px] leading-none tracking-[0.04em] text-[#F3ECE4]">
              KAGE
            </div>
            <div className="mt-0.5 text-[10px] font-semibold tracking-[0.18em] text-[#94897E] uppercase">
              Instant Replay
            </div>
          </div>
        </div>

        {/* Navigation Rail */}
        <nav aria-label="Main sections" className="flex flex-col gap-1">
          {NAV_ITEMS.filter(({ id }) => !(mac && id === "soundboard")).map(({ id, label, Icon }) => {
            const active = tab === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => onTabChange(id)}
                aria-current={active ? "page" : undefined}
                className={`group flex items-center justify-between px-3 py-2 text-[13px] font-medium transition-colors ${
                  mac ? "rounded-[8px]" : "rounded-[10px]"
                } ${
                  active
                    ? mac
                      ? "bg-[#1C1816] text-[#F3ECE4] border border-[#6E655E] shadow-[inset_0_1px_0_rgba(243,236,228,0.06)]"
                      : "bg-[#1A1715] text-[#F3ECE4] border border-[#6E655E]"
                    : "border border-transparent text-[#B5AA9F] hover:bg-[#141210] hover:text-[#F3ECE4]"
                }`}
              >
                <span className="flex items-center gap-2.5">
                  <Icon
                    className={`h-4 w-4 ${
                      active ? "text-[#E6C29F]" : "text-[#94897E] group-hover:text-[#F3ECE4]"
                    }`}
                  />
                  <span>{label}</span>
                </span>
                {id === "library" && (
                  <span className="rounded-md bg-[#12100E] border border-[#282320] px-1.5 py-0.5 text-[10px] tabular-nums text-[#B5AA9F]">
                    {clipCount}
                  </span>
                )}
                {id === "telemetry" && stats.last_error && (
                  <span
                    role="status"
                    aria-label={`Engine error: ${stats.last_error}`}
                    title={stats.last_error}
                    className="rounded bg-[#C92A32] px-1.5 py-0.5 font-mono text-[9px] font-bold text-white"
                  >
                    ERR
                  </span>
                )}
              </button>
            );
          })}
        </nav>

        {/* Active Config Source & Mode Status */}
        <div className="flex flex-col gap-1.5 px-1">
          <div
            className={`rounded-[8px] border bg-[#12100E] px-2.5 py-2 text-[11px] ${
              needsRestart ? "border-[#F5B971]/60" : "border-[#282320]"
            }`}
          >
            <div className="text-[10px] uppercase tracking-[0.14em] text-[#94897E]">
              Active Config
            </div>
            <div
              className="mt-0.5 truncate font-medium text-[#E6C29F]"
              title={configSource.label}
            >
              {configSource.label}
            </div>
            <div className="mt-0.5 truncate font-mono text-[10px] tabular-nums text-[#B5AA9F]">
              {liveSpec}
            </div>
            {needsRestart && (
              <div className="mt-1 font-mono text-[10px] font-medium text-[#F5B971]">
                Restart needed to apply
              </div>
            )}
          </div>
          {ecoActive && (
            <div
              title="Adaptive ECO shortened the Replay Buffer to save battery or RAM"
              className="rounded-[8px] border border-[#F5B971]/40 bg-[#1B1610] px-2.5 py-1 text-[11px] font-medium text-[#F5B971]"
            >
              Adaptive ECO Active
            </div>
          )}
        </div>
      </div>

      {/* Bottom Hardware & Storage Footprint */}
      <div className="rounded-[12px] border border-[#282320] bg-[#12100E] p-3 text-[11px]">
        <div className="flex items-center justify-between text-[#94897E]">
          <span>Encoder</span>
          <span
            className="font-medium text-[#F3ECE4] truncate max-w-[104px]"
            title={stats.encoder.friendly_name}
          >
            {vendor}
          </span>
        </div>
        <div className="mt-1.5 flex items-center justify-between text-[#94897E]">
          <span>Buffer RAM</span>
          <span className="tabular-nums font-medium text-[#B5AA9F]">
            {formatBytes(stats.ring_bytes)}
          </span>
        </div>
        <div className="mt-1.5 flex items-center justify-between text-[#94897E]">
          <span>App RAM</span>
          <span className="tabular-nums font-medium text-[#B5AA9F]">
            {formatBytes(stats.process_rss_bytes)}
          </span>
        </div>
        {diskFreeBytes !== null && (
          <div className="mt-1.5 flex items-center justify-between text-[#94897E]">
            <span>Disk Free</span>
            <span className="tabular-nums font-medium text-[#F3ECE4]">
              {formatBytes(diskFreeBytes)}
            </span>
          </div>
        )}
      </div>
    </aside>
  );
}
