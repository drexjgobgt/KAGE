import { useState } from "react";
import {
  formatCodecLabel,
  type ActiveConfigSource,
  type PendingRestartInfo,
} from "../lib/configState";
import { isMacPlatform } from "../lib/platform";
import { shouldGateForForeground } from "../lib/privacyGate";
import type {
  AppSettings,
  CaptureProfile,
  EngineStats,
  ForegroundGame,
  ProfileMapEntry,
} from "../lib/types";
import { IconPlus, IconRefresh, IconTrash } from "../components/Icons";
import { RestartEngineBanner } from "../components/StatusBanners";
import { ToggleSwitch } from "../components/ToggleSwitch";

interface ProfilesViewProps {
  settings: AppSettings;
  stats: EngineStats;
  configSource: ActiveConfigSource;
  pendingRestart: PendingRestartInfo;
  foreground: ForegroundGame | null;
  busy: boolean;
  onPatchSettings: (patch: Partial<AppSettings>) => void;
  onApplyProfile: (profileId: string) => void;
  onRestartEngine: () => void;
  onSaveProfile: (profile: CaptureProfile) => Promise<boolean>;
  onDeleteProfile: (profileId: string) => void;
  onSetProfileMap: (map: ProfileMapEntry[]) => void;
  onRefreshForeground: () => void;
}

const EMPTY_FORM: CaptureProfile = {
  id: "",
  name: "",
  bufferSeconds: 90,
  targetFps: 60,
  bitrateKbps: 20000,
  codec: "h264",
};

export function ProfilesView({
  settings,
  stats,
  configSource,
  pendingRestart,
  foreground,
  busy,
  onPatchSettings,
  onApplyProfile,
  onRestartEngine,
  onSaveProfile,
  onDeleteProfile,
  onSetProfileMap,
  onRefreshForeground,
}: ProfilesViewProps) {
  const [form, setForm] = useState<CaptureProfile>(EMPTY_FORM);
  const [editing, setEditing] = useState(false);
  const [mapExe, setMapExe] = useState("");
  const [mapProfileId, setMapProfileId] = useState(
    settings.profiles[0]?.id ?? "default",
  );
  const [mapError, setMapError] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const mac = isMacPlatform();
  const effectiveMapProfileId = settings.profiles.some((p) => p.id === mapProfileId)
    ? mapProfileId
    : (settings.profiles[0]?.id ?? "default");
  const selectedMapProfileName =
    settings.profiles.find((p) => p.id === effectiveMapProfileId)?.name ?? "Default";

  const engineRunning = stats.state !== "idle";
  const liveSummary = engineRunning
    ? `${stats.buffer_seconds}s Replay Buffer · ${stats.target_fps} fps · ${(stats.bitrate_kbps / 1000).toFixed(0)} Mbps · ${formatCodecLabel(stats.encoder.codec)}`
    : "Replay Buffer is off (new settings will apply next time you turn it on)";
  const configuredSummary = `${settings.bufferSeconds}s Replay Buffer · ${settings.targetFps} fps · ${(settings.bitrateKbps / 1000).toFixed(0)} Mbps · ${formatCodecLabel(settings.codec)}`;

  const handleSaveForm = async (e: React.FormEvent) => {
    e.preventDefault();
    const id =
      form.id.trim() ||
      form.name
        .trim()
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/(^-|-$)/g, "");
    if (!id || !form.name.trim()) return;
    const ok = await onSaveProfile({ ...form, id, name: form.name.trim() });
    if (ok) {
      setForm(EMPTY_FORM);
      setEditing(false);
    }
  };

  const handleAddMapping = (exeName: string, profileId: string) => {
    const clean = exeName.trim().toLowerCase();
    if (!clean) return;
    if (shouldGateForForeground(clean)) {
      setMapError(
        mac
          ? "Finder and KAGE cannot be mapped as game targets."
          : "Windows Desktop and KAGE cannot be mapped as game targets.",
      );
      return;
    }
    setMapError(null);
    const next = [
      ...settings.profileMap.filter((m) => m.exeName.toLowerCase() !== clean),
      { exeName: clean, profileId },
    ];
    onSetProfileMap(next);
    setMapExe("");
  };

  return (
    <div className="flex flex-col gap-5 p-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="font-display text-4xl leading-none text-[#F3ECE4]">
            Capture Profiles
          </h1>
          <p className="mt-1.5 text-xs text-[#B5AA9F]">
            {mac
              ? "Save Replay Buffer length, FPS, bitrate, and codec presets per game or app."
              : "Save Replay Buffer length, FPS, bitrate, and codec presets per game executable."}
          </p>
        </div>

        <div className="flex items-center gap-3 rounded-[10px] border border-[#282320] bg-[#12100E] px-3.5 py-2 text-xs text-[#F3ECE4]">
          <div>
            <div className="font-medium text-[#F3ECE4]">Auto-switch on game focus</div>
            <div className="text-[11px] text-[#94897E]">
              Applies mapped profile when a listed game is focused.
            </div>
          </div>
          <ToggleSwitch
            checked={settings.autoSwitchProfiles}
            onChange={(v) => onPatchSettings({ autoSwitchProfiles: v })}
            ariaLabel="Auto-switch profiles on game focus"
          />
        </div>
      </div>

      {/* Active Config Source vs Live Engine Summary */}
      <section aria-label="Active Capture Source" className="bezel-outer">
        <div className="bezel-inner flex flex-wrap items-center justify-between gap-4 p-4">
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[10px] font-semibold uppercase tracking-[0.16em] text-[#94897E]">
                Active Config Source
              </span>
              <span className="rounded-[5px] border border-[#E6C29F]/45 bg-[#241D15] px-2 py-0.5 font-mono text-[11px] font-semibold text-[#E6C29F]">
                {configSource.label}
              </span>
              {configSource.kind === "custom" && configSource.differsFromDefault && (
                <span className="text-[11px] text-[#B5AA9F]">
                  Global settings differ from the Default profile.
                </span>
              )}
            </div>
            <div className="mt-1.5 font-mono text-xs tabular-nums text-[#F3ECE4]">
              <span className="text-[#94897E]">Live now: </span>
              {liveSummary}
            </div>
            {pendingRestart.needsRestart && (
              <div className="mt-0.5 font-mono text-[11px] tabular-nums text-[#F5B971]">
                <span>Configured target: </span>
                {configuredSummary}
              </div>
            )}
            <p className="mt-1 text-[11px] text-[#94897E]">
              Replay Buffer length updates immediately. Frame rate, bitrate, and codec changes take effect after restarting the engine.
            </p>
          </div>
        </div>
      </section>

      <RestartEngineBanner
        pendingRestart={pendingRestart}
        busy={busy}
        onRestartEngine={onRestartEngine}
      />

      {/* Live Foreground Detector */}
      <section aria-label="Foreground Application" className="bezel-outer">
        <div className="bezel-inner flex flex-wrap items-center justify-between gap-4 p-4">
          <div className="min-w-0">
            <div className="text-[10px] font-semibold uppercase tracking-[0.16em] text-[#94897E]">
              Focused Game / Window
            </div>
            {foreground ? (
              <div className="mt-1 flex flex-wrap items-center gap-2">
                <span className="font-mono text-sm font-semibold text-[#E6C29F]">
                  {foreground.exe}
                </span>
                <span className="truncate max-w-md text-xs text-[#B5AA9F]">
                  {foreground.title || "Untitled Window"}
                </span>
              </div>
            ) : (
              <div className="mt-1 text-xs text-[#94897E]">
                No foreground window detected yet. Click Detect Window to check again.
              </div>
            )}
          </div>

          <div className="flex items-center gap-2">
            {foreground?.exe && !shouldGateForForeground(foreground.exe) && (
              <button
                type="button"
                title={`Map ${foreground.exe} to the ${selectedMapProfileName} profile`}
                onClick={() => handleAddMapping(foreground.exe, effectiveMapProfileId)}
                className="rounded-full bg-[#E6C29F] px-3.5 py-1.5 text-xs font-semibold text-[#0A0908] hover:bg-[#F0D2B4]"
              >
                Map to {selectedMapProfileName}
              </button>
            )}
            <button
              type="button"
              title="Refresh the currently focused window or game"
              onClick={onRefreshForeground}
              className="inline-flex items-center gap-1.5 rounded-[8px] border border-[#6E655E] bg-[#1A1715] px-3 py-1.5 text-xs text-[#F3ECE4] hover:border-[#E6C29F]"
            >
              <IconRefresh className="h-3.5 w-3.5" />
              <span>Detect Window</span>
            </button>
          </div>
        </div>
      </section>

      {/* Profiles Grid */}
      <section aria-label="Saved Profiles" className="flex flex-col gap-3">
        <div className="flex items-center justify-between">
          <h2 className="font-display text-2xl text-[#F3ECE4]">Presets</h2>
          <button
            type="button"
            onClick={() => {
              setForm(EMPTY_FORM);
              setEditing((s) => !s);
            }}
            className="inline-flex items-center gap-1.5 rounded-[8px] border border-[#6E655E] bg-[#12100E] px-3 py-1.5 text-xs font-medium text-[#E6C29F] hover:border-[#E6C29F]"
          >
            <IconPlus className="h-3.5 w-3.5" />
            <span>{editing ? "Close Editor" : "New Profile"}</span>
          </button>
        </div>

        {editing && (
          <form onSubmit={(e) => void handleSaveForm(e)} className="bezel-outer">
            <div className="bezel-inner grid gap-3 p-4 sm:grid-cols-2 lg:grid-cols-5">
              <label className="flex flex-col gap-1 text-xs">
                <span className="text-[#94897E]">Name</span>
                <input
                  type="text"
                  required
                  value={form.name}
                  onChange={(e) => setForm({ ...form, name: e.target.value })}
                  placeholder="Competitive 120Hz"
                  className="rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-2.5 py-1.5 text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
                />
              </label>

              <label className="flex flex-col gap-1 text-xs">
                <span className="text-[#94897E]">Replay Buffer (sec)</span>
                <input
                  type="number"
                  min={15}
                  max={300}
                  step={15}
                  value={form.bufferSeconds}
                  onChange={(e) =>
                    setForm({ ...form, bufferSeconds: Number(e.target.value) })
                  }
                  className="rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-2.5 py-1.5 font-mono text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
                />
              </label>

              <label className="flex flex-col gap-1 text-xs">
                <span className="text-[#94897E]">FPS</span>
                <select
                  value={form.targetFps}
                  onChange={(e) =>
                    setForm({ ...form, targetFps: Number(e.target.value) })
                  }
                  className="rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-2.5 py-1.5 font-mono text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
                >
                  <option value={30}>30</option>
                  <option value={60}>60</option>
                  <option value={120}>120</option>
                </select>
              </label>

              <label className="flex flex-col gap-1 text-xs">
                <span className="text-[#94897E]">Bitrate (Mbps)</span>
                <input
                  type="number"
                  min={4}
                  max={80}
                  step={2}
                  value={Math.round(form.bitrateKbps / 1000)}
                  onChange={(e) =>
                    setForm({
                      ...form,
                      bitrateKbps: Number(e.target.value) * 1000,
                    })
                  }
                  className="rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-2.5 py-1.5 font-mono text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
                />
              </label>

              <div className="flex items-end gap-2">
                <select
                  value={form.codec}
                  onChange={(e) =>
                    setForm({
                      ...form,
                      codec: e.target.value as "h264" | "hevc",
                    })
                  }
                  aria-label="Profile codec"
                  className="rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-2.5 py-1.5 font-mono text-xs text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
                >
                  <option value="h264">H.264</option>
                  <option value="hevc">HEVC</option>
                </select>
                <button
                  type="submit"
                  className="flex-1 rounded-full bg-[#E6C29F] px-3 py-1.5 text-xs font-semibold text-[#0A0908] hover:bg-[#F0D2B4]"
                >
                  Save
                </button>
              </div>
            </div>
          </form>
        )}

        <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
          {settings.profiles.map((p) => {
            const active = configSource.kind === "profile" && configSource.profileId === p.id;
            const waitingRestart = active && pendingRestart.needsRestart;
            const confirmingDelete = confirmDeleteId === p.id;
            return (
              <div key={p.id} className="bezel-outer">
                <div
                  className={`bezel-inner flex h-full flex-col justify-between gap-3 p-4 ${
                    waitingRestart
                      ? "border-[#F5B971]/70"
                      : active
                        ? "border-[#E6C29F]"
                        : ""
                  }`}
                >
                  <div>
                    <div className="flex items-center justify-between gap-2">
                      <h3 className="text-sm font-semibold text-[#F3ECE4]">
                        {p.name}
                      </h3>
                      {waitingRestart ? (
                        <span className="rounded-[5px] border border-[#F5B971]/50 bg-[#1B1610] px-2 py-0.5 font-mono text-[10px] font-semibold text-[#F5B971]">
                          PENDING RESTART
                        </span>
                      ) : active ? (
                        <span className="rounded-[5px] bg-[#E6C29F] px-2 py-0.5 font-mono text-[10px] font-semibold text-[#0A0908]">
                          {engineRunning ? "ACTIVE · LIVE" : "SELECTED"}
                        </span>
                      ) : null}
                    </div>
                    <div className="mt-2 flex flex-wrap gap-2 font-mono text-xs tabular-nums text-[#B5AA9F]">
                      <span>{p.bufferSeconds}s</span>
                      <span>·</span>
                      <span>{p.targetFps} fps</span>
                      <span>·</span>
                      <span>{(p.bitrateKbps / 1000).toFixed(0)} Mbps</span>
                      <span>·</span>
                      <span>{formatCodecLabel(p.codec)}</span>
                    </div>
                  </div>

                  <div className="flex items-center justify-between gap-2 pt-2 border-t border-[#282320]">
                    <button
                      type="button"
                      disabled={busy || active}
                      title={
                        active
                          ? waitingRestart
                            ? "This profile is applied. Click Restart Engine above to make FPS, bitrate, or codec live."
                            : "This profile is already active"
                          : `Apply the ${p.name} profile`
                      }
                      onClick={() => onApplyProfile(p.id)}
                      className="rounded-full bg-[#E6C29F] px-3.5 py-1 text-xs font-semibold text-[#0A0908] hover:bg-[#F0D2B4] disabled:bg-[#282320] disabled:text-[#94897E]"
                    >
                      {active ? "Applied" : "Apply"}
                    </button>
                    <div className="flex items-center gap-1.5">
                      {!confirmingDelete ? (
                        <>
                          <button
                            type="button"
                            onClick={() => {
                              setForm(p);
                              setEditing(true);
                            }}
                            className="rounded-[6px] border border-[#6E655E] bg-[#1A1715] px-2.5 py-1 text-xs text-[#B5AA9F] hover:border-[#E6C29F] hover:text-[#F3ECE4]"
                          >
                            Edit
                          </button>
                          {p.id !== "default" && (
                            <button
                              type="button"
                              onClick={() => setConfirmDeleteId(p.id)}
                              title={`Delete ${p.name} profile (asks for confirmation)`}
                              aria-label={`Delete ${p.name}`}
                              className="grid h-7 w-7 place-items-center rounded-[6px] border border-[#C92A32]/50 bg-[#1A1011] text-[#FF6B6F] hover:border-[#FF6B6F]"
                            >
                              <IconTrash className="h-3.5 w-3.5" />
                            </button>
                          )}
                        </>
                      ) : (
                        <div className="flex items-center gap-1">
                          <button
                            type="button"
                            onClick={() => {
                              setConfirmDeleteId(null);
                              onDeleteProfile(p.id);
                            }}
                            className="rounded-[6px] bg-[#C92A32] px-2.5 py-1 text-xs font-semibold text-white hover:bg-[#D9363E]"
                          >
                            Confirm
                          </button>
                          <button
                            type="button"
                            onClick={() => setConfirmDeleteId(null)}
                            className="rounded-[6px] border border-[#6E655E] bg-[#12100E] px-2 py-1 text-xs text-[#B5AA9F] hover:text-[#F3ECE4]"
                          >
                            Cancel
                          </button>
                        </div>
                      )}
                    </div>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      </section>

      {/* Process Mappings */}
      <section aria-label="Game Mappings" className="bezel-outer">
        <div className="bezel-inner flex flex-col gap-3 p-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <h2 className="font-display text-2xl text-[#F3ECE4]">
                {mac ? "Application Mappings" : "Game Mappings"}
              </h2>
              <p className="text-xs text-[#94897E]">
                {mac
                  ? "Add app or process names (e.g. cs2 or minecraft) to apply a profile automatically on focus."
                  : "Add game executable names (e.g. cs2.exe) to apply a profile automatically when that game is focused."}
              </p>
            </div>
          </div>

          {!settings.autoSwitchProfiles && (
            <div className="rounded-[8px] border border-[#F5B971]/45 bg-[#1B1610] px-3 py-2 text-xs text-[#F5B971]">
              Auto-switch on game focus is currently OFF. Turn it on above for these game rules to switch profiles automatically.
            </div>
          )}

          {mapError && (
            <div
              role="alert"
              className="rounded-[8px] border border-[#FF6B6F]/50 bg-[#241112] px-3 py-2 text-xs text-[#FF6B6F]"
            >
              {mapError}
            </div>
          )}

          <form
            onSubmit={(e) => {
              e.preventDefault();
              handleAddMapping(mapExe, effectiveMapProfileId);
            }}
            className="flex flex-wrap items-center gap-2"
          >
            <input
              type="text"
              value={mapExe}
              onChange={(e) => setMapExe(e.target.value)}
              placeholder={mac ? "e.g. cs2 or minecraft" : "e.g. cs2.exe"}
              aria-label={mac ? "Application or process name" : "Executable file name"}
              className="min-w-[180px] flex-1 rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-3 py-1.5 font-mono text-xs text-[#F3ECE4] placeholder:text-[#94897E] focus:border-[#E6C29F] focus:outline-none"
            />
            <select
              value={effectiveMapProfileId}
              onChange={(e) => setMapProfileId(e.target.value)}
              aria-label="Target profile"
              className="rounded-[8px] border border-[#6E655E] bg-[#0A0908] px-3 py-1.5 text-xs text-[#F3ECE4] focus:border-[#E6C29F] focus:outline-none"
            >
              {settings.profiles.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
            <button
              type="submit"
              disabled={!mapExe.trim()}
              title={!mapExe.trim() ? "Enter a game executable name first (e.g. cs2.exe)" : "Add automatic profile rule"}
              className="rounded-full bg-[#E6C29F] px-4 py-1.5 text-xs font-semibold text-[#0A0908] hover:bg-[#F0D2B4] disabled:bg-[#282320] disabled:text-[#94897E]"
            >
              Add Rule
            </button>
          </form>

          {settings.profileMap.length === 0 ? (
            <div className="rounded-[8px] border border-[#282320] bg-[#0D0B0A] p-4 text-xs text-[#94897E]">
              {mac
                ? "No game application rules configured yet."
                : "No game rules configured yet. Launch a game and click Detect Window above, or type its .exe name."}
            </div>
          ) : (
            <div className="divide-y divide-[#282320] rounded-[8px] border border-[#282320] bg-[#0D0B0A]">
              {settings.profileMap.map((entry) => {
                const prof = settings.profiles.find((p) => p.id === entry.profileId);
                return (
                  <div
                    key={entry.exeName}
                    className="flex items-center justify-between gap-2 px-3 py-2 text-xs"
                  >
                    <div className="flex items-center gap-3">
                      <span className="font-mono font-medium text-[#F3ECE4]">
                        {entry.exeName}
                      </span>
                      <span className="text-[#94897E]">-&gt;</span>
                      <span className="text-[#E6C29F]">
                        {prof?.name ?? entry.profileId}
                      </span>
                    </div>
                    <button
                      type="button"
                      onClick={() =>
                        onSetProfileMap(
                          settings.profileMap.filter(
                            (m) => m.exeName !== entry.exeName,
                          ),
                        )
                      }
                      title={`Remove mapping for ${entry.exeName}`}
                      aria-label={`Remove mapping for ${entry.exeName}`}
                      className="grid h-7 w-7 place-items-center rounded-[6px] text-[#94897E] hover:bg-[#1A1011] hover:text-[#FF6B6F]"
                    >
                      <IconTrash className="h-3.5 w-3.5" />
                    </button>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </section>
    </div>
  );
}
