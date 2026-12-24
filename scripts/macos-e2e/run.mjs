// End-to-end audio check for KAGE on macOS. Launches the real app, drives it with real global
// hotkeys, and records what comes out of the virtual cable and the "headphones".
//
//   node scripts/macos-e2e/run.mjs <KAGE binary> <cable tool> [mic test binary]
//   SOAK_MINUTES=15 SOAK_SOUNDBOARD=on|off node scripts/macos-e2e/run.mjs ...
//
// Needs three loopback drivers: BlackHole 16ch stands in for the microphone, BlackHole 64ch for
// the headphones, and VB-Cable or BlackHole 2ch is the virtual cable under test.
import { spawn, spawnSync, execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

const [app, tool, micTestBin] = process.argv.slice(2);
const MIC = "BlackHole 16ch";
const PHONES = "BlackHole 64ch";
const RATE = 48000;
const work = process.env.KAGE_E2E_OUT ?? mkdtempSync(join(tmpdir(), "kage-e2e-"));
mkdirSync(work, { recursive: true });
const sleep = (s) => new Promise((r) => setTimeout(r, s * 1000));
const now = () => Date.now() / 1000;
const results = [];

function check(name, ok, detail) {
  results.push({ name, ok, detail });
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}  ${detail}`);
}
/** The test machine disturbed its own input, so this says nothing about KAGE. */
function inconclusive(name, detail) {
  results.push({ name, ok: null, detail });
  console.log(`????  ${name}  ${detail}`);
}
const near = (v, want, tol) => Math.abs(v - want) <= want * tol;

// ------------------------------------------------------------------ analysis

/** Amplitude of one frequency. */
function amp(x, hz) {
  let re = 0;
  let im = 0;
  for (let i = 0; i < x.length; i++) {
    const w = (2 * Math.PI * hz * i) / RATE;
    re += x[i] * Math.cos(w);
    im -= x[i] * Math.sin(w);
  }
  return (2 * Math.hypot(re, im)) / Math.max(1, x.length);
}
const rms = (x) => Math.sqrt(x.reduce((a, v) => a + v * v, 0) / Math.max(1, x.length));
const peak = (x) => x.reduce((a, v) => Math.max(a, Math.abs(v)), 0);
const db = (r) => 20 * Math.log10(Math.max(r, 1e-9));

/** Places where a steady tone jumps in phase or drops out: lost, repeated or silent samples. */
function glitches(x, hz, block = 480) {
  let last = null;
  let count = 0;
  const mags = [];
  for (let s = 0; s + block <= x.length; s += block) {
    let re = 0;
    let im = 0;
    for (let i = s; i < s + block; i++) {
      const w = (2 * Math.PI * hz * i) / RATE;
      re += x[i] * Math.cos(w);
      im -= x[i] * Math.sin(w);
    }
    const phase = Math.atan2(im, re);
    const mag = (2 * Math.hypot(re, im)) / block;
    if (last !== null) {
      let d = Math.abs(phase - last);
      if (d > Math.PI) d = 2 * Math.PI - d;
      if (d > 0.15) count++;
    }
    mags.push(mag);
    last = phase;
  }
  // A 1 ms hole keeps the phase but takes 10% off its block.
  const level = [...mags].sort((a, b) => a - b)[mags.length >> 1];
  return count + mags.filter((m) => m < level * 0.92).length;
}

// ------------------------------------------------------------------- devices

function startRec(seconds, names) {
  const prefix = join(work, `rec${Math.random().toString(36).slice(2)}-`);
  const p = spawn(tool, ["rec", String(seconds), prefix, ...names], { stdio: ["ignore", "pipe", "inherit"] });
  const ready = new Promise((r) => p.stdout.once("data", r));
  const done = new Promise((resolve, reject) =>
    p.on("exit", (code) => {
      if (code !== 0) return reject(new Error(`recorder exited ${code}`));
      resolve(
        names.map((name, i) => {
          const raw = readFileSync(`${prefix}${i}.f32`);
          const info = JSON.parse(readFileSync(`${prefix}${i}.json`, "utf8"));
          const pcm = new Float32Array(raw.buffer, raw.byteOffset, raw.length / 4);
          return {
            name,
            info,
            pcm,
            at: (t, len) => {
              const s = Math.max(0, Math.round((t - info.start) * RATE));
              return pcm.subarray(s, s + Math.round(len * RATE));
            },
          };
        }),
      );
    }),
  );
  return { ready, done };
}
/** Time from the first sample leaving a player to it arriving at the far end of the cable. */
async function cableDelay() {
  const rec = startRec(3, [CABLE]);
  await rec.ready;
  await sleep(0.5);
  const first = Number(execFileSync(tool, ["play", CABLE, "tone:440", "0.25", "1.5"], { encoding: "utf8" }).match(/FIRST ([\d.]+)/)[1]);
  const [cable] = await rec.done;
  return (cable.info.start + cable.pcm.findIndex((v) => Math.abs(v) > 0.02) / RATE - first) * 1000;
}
const play = (what, amplitude, seconds, device = MIC) =>
  spawn(tool, ["play", device, what, String(amplitude), String(seconds)], { stdio: ["ignore", "ignore", "inherit"] });
const key = (k) => Number(execFileSync(tool, ["key", k], { encoding: "utf8" }));
const setDefault = (name) => execFileSync(tool, ["default", name]);

// ----------------------------------------------------------------------- app

function toneWav(path, hz, amplitude, seconds, rate = 44100) {
  const n = Math.round(rate * seconds);
  const b = Buffer.alloc(44 + n * 2);
  b.write("RIFF", 0);
  b.writeUInt32LE(36 + n * 2, 4);
  b.write("WAVEfmt ", 8);
  b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20);
  b.writeUInt16LE(1, 22);
  b.writeUInt32LE(rate, 24);
  b.writeUInt32LE(rate * 2, 28);
  b.writeUInt16LE(2, 32);
  b.writeUInt16LE(16, 34);
  b.write("data", 36);
  b.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) {
    b.writeInt16LE(Math.round(Math.sin((2 * Math.PI * hz * i) / rate) * amplitude * 32767), 44 + i * 2);
  }
  writeFileSync(path, b);
}

const clips = join(work, "clips");
mkdirSync(clips);
const tone = join(work, "tone1000.wav");
toneWav(tone, 1000, 0.5, 6);

/** Spoken-like syllables (0.6 s on, 0.4 s off) over steady noise; same recipe as the Rust test. */
const speech = join(work, "speech.f32");
const NOISE_DB = db(0.02 / Math.sqrt(3));
{
  const x = new Float32Array(RATE * 6);
  let seed = 0x12345678;
  for (let i = 0; i < x.length; i++) {
    seed ^= seed << 13;
    seed ^= seed >>> 17;
    seed ^= seed << 5;
    let v = ((seed >>> 0) / 0xffffffff * 2 - 1) * 0.02;
    const t = i / RATE;
    if (t % 1 < 0.6) {
      const f0 = 140 + 20 * Math.sin(2 * Math.PI * 0.7 * t);
      for (let h = 1; h <= 20; h++) v += (Math.sin(2 * Math.PI * f0 * h * t) / h) * 0.12;
    }
    x[i] = v;
  }
  writeFileSync(speech, Buffer.from(x.buffer));
}

/** Quietest and loudest 100 ms, in dBFS: the noise between words, and the voice. */
function floorAndVoice(x) {
  const levels = [];
  for (let s = 0; s + 4800 <= x.length; s += 4800) levels.push(db(rms(x.subarray(s, s + 4800))));
  return { floor: Math.min(...levels), voice: Math.max(...levels) };
}

/** Loudest 100 ms of the same recipe on Windows, from the reference the Rust test pins. */
const WINDOWS_VOICE_DB = Math.max(
  ...readFileSync(new URL("../../src-tauri/src/media/testdata/denoise_reference.txt", import.meta.url), "utf8").trim().split("\n").map(Number),
);

function checkDenoise(where, raw, clean) {
  const text = (r) => `between words ${r.floor.toFixed(1)} dB, voice ${r.voice.toFixed(1)} dB`;
  check(`control: ${where} without denoise keeps the noise`, Math.abs(raw.floor - NOISE_DB) < 1, text(raw));
  check(`${where} with AI Denoise removes 20 dB of noise`, clean.floor <= raw.floor - 20, text(clean));
  check(`${where} with AI Denoise keeps the voice as loud as on Windows`, Math.abs(clean.voice - WINDOWS_VOICE_DB) < 1, `${clean.voice.toFixed(1)} dB, Windows ${WINDOWS_VOICE_DB.toFixed(1)} dB`);
}

const RAW = { micNoiseSuppression: false, micVoiceGate: false, micHighpassFilter: false };

function settings(over = {}) {
  return {
    bufferSeconds: 30, targetFps: 30, bitrateKbps: 6000, codec: "h264", monitorIndex: 0,
    captureSystemAudio: true, captureMicrophone: false, outputDir: clips,
    hotkeySave: "Alt+C", hotkeyToggle: "Alt+Shift+C", hotkeyRecord: "Alt+R",
    openTrimmerAfterSave: false, minimizeToTray: true, autostartBuffer: false, playSaveSound: false,
    micDeviceId: MIC_UID, soundboardEnabled: true, virtualMicEnabled: true,
    virtualMicInputDeviceId: MIC_UID, soundboardMonitor: true, soundboardMonitorVolume: 80,
    soundboardFriendsVolume: 80, soundboardStopAllHotkey: "Alt+0", soundboardRepressStops: true,
    soundboardSlots: [{ id: "tone", name: "Tone", file: tone, hotkey: "Alt+1", volume: 100 }],
    ...RAW, ...over,
  };
}

let runs = 0;
/** Opens KAGE like a double-click, so macOS asks permission for KAGE itself, not for this shell. */
async function openAsApp(home, logPath) {
  const bundle = app.slice(0, app.indexOf(".app/") + 4);
  execFileSync("open", ["-n", "--env", `HOME=${home}`, "--stderr", logPath, bundle]);
  await sleep(2);
  const pid = Number(execFileSync("pgrep", ["-n", "-f", app], { encoding: "utf8" }));
  return { pid, exitCode: null, kill: (s) => process.kill(pid, s) };
}

async function withApp(over, body, { asApp = false } = {}) {
  const home = join(work, `home${++runs}`);
  const dir = join(home, "Library", "Application Support", "KAGE");
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "settings.json"), JSON.stringify(settings(over)));
  const logPath = join(work, `app${runs}.log`);
  const log = openSync(logPath, "w");
  const p = asApp ? await openAsApp(home, logPath) : spawn(app, [], { env: { ...process.env, HOME: home }, stdio: ["ignore", log, log] });
  try {
    await sleep(6);
    // The hotkeys must work while another app is in front, as in a game.
    spawnSync("open", ["-a", "TextEdit"]);
    await sleep(1.5);
    if (p.exitCode !== null) throw new Error(`KAGE exited with ${p.exitCode}`);
    await body(p);
  } catch (e) {
    check("scenario completed", false, String(e));
  } finally {
    p.kill("SIGKILL");
    const text = readFileSync(logPath, "utf8").trim().split("\n");
    console.log(`--- KAGE log (last 25 of ${text.length} lines)\n${text.slice(-25).join("\n")}\n---`);
    await sleep(1.5);
  }
}

// ----------------------------------------------------------------- scenarios

const list = execFileSync(tool, ["list"], { encoding: "utf8" });
console.log(list);
const rows = list.split("\n").map((l) => l.split("\t"));
const MIC_UID = rows.find((r) => r[1] === MIC)?.[2];
const CABLE = ["BlackHole 2ch", "VB-Cable"].find((n) => rows.some((r) => r[1] === n));
if (!MIC_UID || !CABLE) throw new Error("loopback drivers are missing");
console.log(`cable under test: ${CABLE}\n`);
setDefault(PHONES);
console.log(execFileSync(tool, ["capture", MIC_UID, "4"], { encoding: "utf8" }));

async function voiceAndSounds() {
  const driver = await cableDelay();
  await withApp({}, async () => {
    const rec = startRec(34, [MIC, CABLE, PHONES]);
    await rec.ready;
    const quiet = now();
    await sleep(2.5);
    const voice = now();
    play("tone:440", 0.25, 30);
    await sleep(11.5);
    const t1 = key("1");
    await sleep(2.5);
    const t2 = key("1"); // press again = stop
    await sleep(2);
    const t3 = key("1");
    await sleep(1.5);
    const t4 = key("0"); // stop all
    await sleep(2);
    const t5 = key("1"); // left alone: must end by itself after 6 s
    const [mic, cable, phones] = await rec.done;

    const silent = rms(cable.at(quiet + 0.3, 1.8));
    check("control: silent mic gives a silent cable", silent < 1e-4, `rms ${silent.toExponential(1)}`);

    const steady = cable.at(voice + 1.5, 9);
    const g = glitches(steady, 440);
    const gRef = glitches(mic.at(voice + 1.5, 9), 440);
    const level = amp(steady, 440);
    if (gRef > 0) {
      inconclusive("real mic reaches the cable without gaps", `${g} glitches, but the fake mic itself has ${gRef}`);
    } else {
      check("real mic reaches the cable", near(level, 0.25, 0.05), `440 Hz ${level.toFixed(3)}, want 0.250`);
      check("mic audio has no gaps for 9 s", g === 0, `${g} glitches`);
    }

    const onset = (r) => {
      const x = r.at(quiet, 34);
      const i = x.findIndex((v) => Math.abs(v) > 0.02);
      return Math.max(quiet, r.info.start) + i / RATE;
    };
    const delay = (onset(cable) - onset(mic)) * 1000;
    // VB-Cable buffers a lot by itself, so only BlackHole shows what KAGE costs.
    const kageOnly = CABLE.startsWith("BlackHole");
    check(
      kageOnly ? "voice arrives within 100 ms" : "INFO: voice delay including VB-Cable's own buffer",
      delay > 0 && (!kageOnly || delay < 100),
      `${delay.toFixed(1)} ms (a plain player through ${CABLE}: ${driver.toFixed(1)} ms)`,
    );

    const w = cable.at(t1 + 0.6, 1.6);
    check("Option+1 reaches friends", near(amp(w, 1000), 0.4, 0.05), `1 kHz ${amp(w, 1000).toFixed(3)}, want 0.400`);
    check("voice continues under the sound", near(amp(w, 440), 0.25, 0.05), `440 Hz ${amp(w, 440).toFixed(3)}`);
    check("no clipping", peak(w) < 0.999, `peak ${peak(w).toFixed(3)}`);
    const h = phones.at(t1 + 0.6, 1.6);
    check("Option+1 reaches headphones", near(amp(h, 1000), 0.4, 0.05), `1 kHz ${amp(h, 1000).toFixed(3)}, want 0.400`);
    const hg = glitches(h, 1000);
    check("headphone sound has no gaps", hg === 0, `${hg} glitches`);
    check("own voice is not in headphones", amp(h, 440) < 1e-3, `440 Hz ${amp(h, 440).toExponential(1)}`);
    for (const [label, t] of [["pressing Option+1 again stops", t2], ["Option+0 stops all", t4]]) {
      const c = amp(cable.at(t + 0.6, 1.2), 1000);
      const p = amp(phones.at(t + 0.6, 1.2), 1000);
      check(label, c < 1e-3 && p < 1e-3, `cable ${c.toExponential(1)}, headphones ${p.toExponential(1)}`);
    }
    check("sound plays again after a stop", amp(cable.at(t3 + 0.5, 0.8), 1000) > 0.35, `1 kHz ${amp(cable.at(t3 + 0.5, 0.8), 1000).toFixed(3)}`);
    const playing = amp(cable.at(t5 + 4.5, 0.8), 1000);
    const ended = amp(cable.at(t5 + 6.6, 0.8), 1000);
    check("sound lasts its full length, then ends", playing > 0.35 && ended < 1e-3, `at 4.5 s ${playing.toFixed(3)}, at 6.6 s ${ended.toExponential(1)}`);
  });
}

async function speechLevels(over) {
  let level = { floor: NaN, voice: NaN };
  await withApp(over, async () => {
    const rec = startRec(11, [CABLE]);
    await rec.ready;
    const t = now();
    play(`file:${speech}`, 1, 12);
    const [cable] = await rec.done;
    level = floorAndVoice(cable.at(t + 6, 4));
  });
  return level;
}

async function denoise() {
  const raw = await speechLevels({});
  const clean = await speechLevels({ micNoiseSuppression: true, micVoiceGate: true, micHighpassFilter: true });
  checkDenoise("Virtual Mic", raw, clean);
}

/** A user who refuses the microphone must still have a working soundboard. */
async function micDenied() {
  await withApp({}, async (p) => {
    const refused = press("Don\u2019t Allow");
    check("macOS asks for the microphone", refused, refused ? "pressed Don't Allow" : "no dialog appeared");
    await sleep(2);
    const rec = startRec(6, [CABLE, PHONES]);
    await rec.ready;
    play("tone:440", 0.25, 6);
    await sleep(1);
    const t = key("1");
    const [cable, phones] = await rec.done;
    const v = amp(cable.at(t + 1, 2), 440);
    const s = amp(phones.at(t + 1, 2), 1000);
    check("mic refused: no voice leaves the Mac", v < 1e-3, `440 Hz ${v.toExponential(1)}`);
    check("mic refused: Option+1 still plays in headphones", near(s, 0.4, 0.05), `1 kHz ${s.toFixed(3)}`);
    const alive = spawnSync("kill", ["-0", String(p.pid)]).status === 0;
    check("mic refused: KAGE keeps running", alive, alive ? "alive" : "gone");
    spawnSync("screencapture", ["-x", join(work, "mic-denied.png")]);
  }, { asApp: true });
}

async function recovery() {
  await withApp({}, async (p) => {
    // Restarting coreaudiod drops every device at once, the harshest form of unplugging.
    spawnSync("sudo", ["killall", "coreaudiod"]);
    await sleep(12);
    setDefault(PHONES);
    const rec = startRec(7, [CABLE, PHONES, MIC]);
    await rec.ready;
    play("tone:440", 0.25, 8);
    await sleep(2);
    const t = key("1");
    const [cable, phones, mic] = await rec.done;
    const v = amp(cable.at(t + 1, 2), 440);
    const s = amp(phones.at(t + 1, 2), 1000);
    check("Virtual Mic recovers after audio devices vanish", near(v, 0.25, 0.1), `440 Hz ${v.toFixed(3)}, in the fake mic ${amp(mic.at(t + 1, 2), 440).toFixed(3)}`);
    check("headphones recover after audio devices vanish", near(s, 0.4, 0.1), `1 kHz ${s.toFixed(3)}`);
    if (v < 0.2 || s < 0.3) {
      spawnSync("screencapture", ["-x", join(work, `norecovery${runs}.png`)]);
      spawnSync("sample", [String(p.pid), "1", "-mayDie", "-file", join(work, `norecovery${runs}.txt`)]);
    }
  });
}

/** Many restarts of the audio system. Runs only when named in KAGE_E2E_ONLY. */
async function recoveryRepeat() {
  for (let i = 0; i < 9; i++) await recovery();
}

async function cableAsSpeakers() {
  setDefault(CABLE);
  await withApp({ soundboardMonitor: false }, async () => {
    const rec = startRec(5, [CABLE]);
    await rec.ready;
    const t = now();
    play("tone:440", 0.25, 5);
    const [cable] = await rec.done;
    const v = amp(cable.at(t + 1.5, 2.5), 440);
    check("refuses to run while the cable is the Mac's speaker", v < 1e-3, `440 Hz ${v.toExponential(1)}`);
    setDefault(PHONES);
    await sleep(8);
    const rec2 = startRec(4, [CABLE]);
    await rec2.ready;
    const t2 = now();
    play("tone:440", 0.25, 4);
    const [again] = await rec2.done;
    const v2 = amp(again.at(t2 + 1.5, 1.5), 440);
    check("starts by itself once the speaker is switched back", near(v2, 0.25, 0.1), `440 Hz ${v2.toFixed(3)}`);
  });
  setDefault(PHONES);
}

const mp4s = (dir) =>
  readdirSync(dir, { recursive: true }).map(String).filter((f) => f.endsWith(".mp4")).map((f) => join(dir, f));

/** Lets KAGE.app use the mic and the screen. System audio stays unanswered: macOS ignores a
 *  hand-written grant for it, so the test has to press Allow like a user. */
function allowMicAndScreen() {
  const db = "Library/Application Support/com.apple.TCC/TCC.db";
  const grant = (s) =>
    `create temp table t as select * from access where service='${s}' and auth_value=2 limit 1;` +
    "update t set client='app.kage.studio', client_type=0, csreq=null; insert or replace into access select * from t;";
  for (const [cmd, ...args] of [
    ["sqlite3", join(homedir(), db), grant("kTCCServiceMicrophone")],
    ["sudo", "sqlite3", `/${db}`, grant("kTCCServiceScreenCapture")],
  ]) {
    const r = spawnSync(cmd, args, { encoding: "utf8" });
    if (r.status !== 0) console.log(`permission grant failed: ${r.stderr}`);
  }
  spawnSync("sudo", ["killall", "tccd"]);
}

/** Presses a button in a macOS permission dialog. Returns whether there was one. */
function press(button) {
  const script = `tell application "System Events" to tell process "UserNotificationCenter" to click button "${button}" of window 1`;
  return spawnSync("osascript", ["-e", script], { encoding: "utf8" }).status === 0;
}

/** Records with a tone in the fake mic, plays one sound, saves a replay and returns its samples. */
async function recordClip(over, before440, options) {
  let left = null;
  const before = new Set(mp4s(clips));
  await withApp({ autostartBuffer: true, captureMicrophone: true, ...over }, async (p) => {
    await sleep(3);
    await before440?.(p);
    play("tone:440", 0.25, 12);
    await sleep(3);
    key("1");
    await sleep(6);
    key("c");
    // A slow machine needs a while to finish writing the file.
    const wav = join(work, `clip${runs}.wav`);
    let saved = false;
    for (let i = 0; i < 12 && !saved; i++) {
      await sleep(2);
      const clip = mp4s(clips).find((f) => !before.has(f));
      // Stacked macOS permission dialogs can swallow a key press, so press again as a user would.
      if (!clip && i === 3) {
        console.log("  no clip after 8 s, pressing Option+C again");
        key("c");
      }
      saved = !!clip && spawnSync("afconvert", ["-f", "WAVE", "-d", "LEF32@48000", "-c", "2", clip, wav]).status === 0;
    }
    if (!saved) {
      spawnSync("screencapture", ["-x", join(work, `noclip${runs}.png`)]);
      spawnSync("sample", [String(p.pid), "1", "-mayDie", "-file", join(work, `noclip${runs}.txt`)]);
      return;
    }
    const raw = readFileSync(wav);
    const at = raw.indexOf("data") + 8;
    const all = new Float32Array(raw.buffer.slice(raw.byteOffset + at, raw.byteOffset + at + ((raw.length - at) >> 3) * 8));
    left = all.filter((_, i) => i % 2 === 0);
  }, options);
  return left;
}

/** The first second in which one tone is at its loudest, so the seconds after it are still inside the sound. */
function loudest(x, hz) {
  let best = { a: 0, s: 0 };
  for (let s = 0; s + RATE <= x.length; s += RATE / 4) {
    const a = amp(x.subarray(s, s + RATE), hz);
    if (a > best.a * 1.01) best = { a, s };
  }
  return best;
}

// Screen capture hears every app, including the tool that plays the voice into the fake
// microphone. Muting that tool leaves the microphone as the only way in, as with a real mic.
const muteTool = { audioAppIsolation: true, audioAppMode: "exclude", audioAppTargets: ["cable"] };
// The mixer lowers both sources by 3 dB while both are live, on Windows too.
const MIX = 0.707;

async function savedClip() {
  const plain = await recordClip({});
  if (!plain) return check("replay clip saved", false, "no MP4 (is Screen Recording allowed for this session?)");
  const s = loudest(plain, 1000).a;
  check("clip contains the soundboard sound once", near(s, 0.4 * MIX, 0.05), `1 kHz ${s.toFixed(3)}, want ${(0.4 * MIX).toFixed(3)}`);

  // Nobody answers the system audio dialog. The microphone must be recorded anyway.
  allowMicAndScreen();
  const unanswered = await recordClip(muteTool, null, { asApp: true });
  const [v0, s0] = unanswered ? [loudest(unanswered, 440).a, loudest(unanswered, 1000).a] : [0, 0];
  check("app filter with the permission dialog open still records the mic", v0 > 0.25 * MIX * 0.95, `440 Hz ${v0.toFixed(3)}`);
  console.log(`  soundboard sound in that clip: ${s0.toFixed(3)}`);

  let pressed = false;
  const answer = async () => {
    for (let i = 0; i < 5 && press("Allow"); i++) {
      pressed = true;
      await sleep(1);
    }
    await sleep(2);
  };
  const clean = await recordClip(muteTool, answer, { asApp: true });
  check("macOS asks once for system audio", pressed, pressed ? "pressed Allow" : "no dialog appeared");
  if (!clean) return check("replay clip saved with the app filter", false, "no MP4");
  checkFilteredClip("quiet Mac", clean);

  // macOS starts the tap only when another app makes a sound, so test that path as well.
  const other = join(work, "otherapp");
  copyFileSync(tool, other);
  const music = spawn(other, ["play", PHONES, "tone:2500", "0.4", "60"], { stdio: "ignore" });
  const busy = await recordClip(muteTool, null, { asApp: true });
  music.kill();
  if (!busy) return check("replay clip saved while another app plays", false, "no MP4");
  checkFilteredClip("another app plays", busy);
  const m = loudest(busy, 2500).a;
  check("app filter: the other app is in the clip", m > 1e-3, `2.5 kHz ${m.toFixed(4)}`);
}

function checkFilteredClip(when, clean) {
  const best = loudest(clean, 1000);
  const w = clean.subarray(best.s, best.s + RATE);
  for (const [what, hz, level] of [["soundboard sound", 1000, 0.4], ["voice", 440, 0.25]]) {
    const got = amp(w, hz);
    check(`app filter, ${when}: clip contains the ${what} once`, near(got, level * MIX, 0.05), `${hz} Hz ${got.toFixed(3)}, want ${(level * MIX).toFixed(3)}`);
  }
  // 50 ms holds whole cycles of both tones, so they do not disturb each other.
  // Skip the first moments, where the sound may still be starting.
  const from = best.s + RATE / 4;
  const long = clean.subarray(from, from + RATE * 3);
  const [v, sg] = [glitches(long, 440, 2400), glitches(long, 1000, 2400)];
  check(`app filter, ${when}: voice has no gaps for 3 s`, best.a > 0.1 && v === 0, `${v} glitches`);
  check(`app filter, ${when}: soundboard sound has no gaps for 3 s`, best.a > 0.1 && sg === 0, `${sg} glitches`);
}

/** Saves many filtered clips. Runs only when named in KAGE_E2E_ONLY. */
async function clipRepeat() {
  allowMicAndScreen();
  for (let i = 1; i <= 6; i++) {
    const clip = await recordClip(muteTool, () => press("Allow"), { asApp: true });
    check(`clip ${i} saved`, !!clip, clip ? "ok" : "no MP4");
  }
}

/** Restarts the audio service again and again. Runs only when named in KAGE_E2E_ONLY. */
async function recoveryStress() {
  const end = now() + 11 * 60;
  let kills = 0;
  let frozen = 0;
  let slowest = 0;
  while (now() < end) {
    await withApp({}, async (p) => {
      const log = join(work, `app${runs}.log`);
      const presses = () => readFileSync(log, "utf8").split("alt+Digit1").length;
      while (now() < end) {
        spawnSync("sudo", ["killall", "coreaudiod"]);
        kills++;
        // launchd delays the next start of a service that ran for less than 10 s.
        await sleep(11);
        const before = presses();
        const since = now();
        key("1");
        await sleep(1.5);
        if (presses() > before) continue;
        // A test machine can need many seconds to restart its audio. A freeze never ends.
        spawnSync("sample", [String(p.pid), "1", "-mayDie", "-file", join(work, `norecovery${runs}-${kills}.txt`)]);
        while (presses() === before && now() - since < 60) await sleep(1);
        slowest = Math.max(slowest, now() - since);
        if (presses() > before) continue;
        frozen++;
        spawnSync("sample", [String(p.pid), "1", "-mayDie", "-file", join(work, `norecovery${runs}-${kills}-60s.txt`)]);
        return;
      }
    });
  }
  check("KAGE keeps responding while the audio service restarts", kills > 0 && frozen === 0, `${frozen} freezes in ${kills} restarts, slowest answer ${slowest.toFixed(0)} s`);
}

async function micTest() {
  if (!micTestBin || !existsSync(micTestBin)) return;
  const rec = startRec(18, [PHONES]);
  await rec.ready;
  play(`file:${speech}`, 1, 20);
  const out = spawn(micTestBin, ["mac_mic_test_live", "--ignored", "--nocapture"], {
    env: { ...process.env, KAGE_E2E_MIC: MIC_UID },
    stdio: ["ignore", "pipe", "inherit"],
  });
  let text = "";
  out.stdout.on("data", (d) => (text += d));
  const [phones] = await rec.done;
  console.log(text);
  const t = (m) => Number(text.match(new RegExp(`${m} ([\\d.]+)`))?.[1]);
  const raw = floorAndVoice(phones.at(t("RAW") + 2, 3));
  const clean = floorAndVoice(phones.at(t("PROCESSED") + 2, 3));
  const off = rms(phones.at(t("OFF") + 0.5, 1));
  checkDenoise("mic test", raw, clean);
  check("mic test Off is silent", off < 1e-4, `rms ${off.toExponential(1)}`);
}

/** Long run: CPU, memory and threads with the soundboard off or on, then a leak scan. */
async function soak() {
  const minutes = Number(process.env.SOAK_MINUTES);
  const on = process.env.SOAK_SOUNDBOARD === "on";
  await withApp({ soundboardEnabled: on, virtualMicEnabled: on }, async (p) => {
    play(`file:${speech}`, 1, minutes * 60 + 30);
    const samples = [];
    const seconds = (t) => t.split(":").reduce((acc, v) => acc * 60 + Number(v), 0);
    const end = now() + minutes * 60;
    while (now() < end) {
      if (on) key("1");
      await sleep(10);
      const [rss, cpu] = execFileSync("ps", ["-o", "rss=,time=", "-p", String(p.pid)], { encoding: "utf8" }).trim().split(/\s+/);
      const threads = execFileSync("ps", ["-M", "-p", String(p.pid)], { encoding: "utf8" }).trim().split("\n").length - 1;
      samples.push({ t: now(), rss: rss / 1024, cpu: seconds(cpu), threads });
    }
    // Skip the first fifth: WebView start-up and caches filling.
    const x = samples.slice(Math.ceil(samples.length / 5));
    const part = (list) => list.reduce((acc, v) => acc + v.rss, 0) / list.length;
    const half = Math.floor(x.length / 2);
    const growth = part(x.slice(half)) - part(x.slice(0, half));
    const cpu = ((x.at(-1).cpu - x[0].cpu) / (x.at(-1).t - x[0].t)) * 100;
    const threads = x.map((v) => v.threads);
    console.log(`SOAK soundboard=${on ? "on" : "off"} minutes=${minutes} cpu=${cpu.toFixed(2)}% rss=${part(x).toFixed(1)}MB growth=${growth.toFixed(2)}MB threads=${Math.min(...threads)}-${Math.max(...threads)}`);
    check("memory does not grow", growth < 5, `${growth.toFixed(2)} MB between halves`);
    check("threads do not grow", threads.at(-1) <= threads[0] + 3, `${threads[0]} to ${threads.at(-1)}`);
    const leaks = spawnSync("sudo", ["leaks", String(p.pid)], { encoding: "utf8", maxBuffer: 1 << 28 }).stdout ?? "";
    console.log(leaks.split("\n").filter((l) => /leaks for|ROOT|kage|Kage/.test(l)).slice(0, 40).join("\n"));
  });
}

const audio = [voiceAndSounds, denoise, micTest, cableAsSpeakers, micDenied, savedClip, recovery];
const only = process.env.KAGE_E2E_ONLY ? process.env.KAGE_E2E_ONLY.split(",") : null;
const chosen = only ? [...audio, clipRepeat, recoveryRepeat, recoveryStress].filter((s) => only.includes(s.name)) : audio;
for (const scenario of process.env.SOAK_MINUTES ? [soak] : chosen) {
  console.log(`\n== ${scenario.name}`);
  try {
    await scenario();
  } catch (e) {
    check(`${scenario.name} completed`, false, String(e));
  }
}

const failed = results.filter((r) => r.ok === false);
const unknown = results.filter((r) => r.ok === null).length;
console.log(`\n${results.length - failed.length - unknown}/${results.length} passed on ${CABLE}, ${unknown} inconclusive`);
if (process.env.GITHUB_STEP_SUMMARY) {
  const table = results.map((r) => `| ${r.ok ? "pass" : r.ok === null ? "inconclusive" : "**FAIL**"} | ${r.name} | ${r.detail} |`).join("\n");
  writeFileSync(process.env.GITHUB_STEP_SUMMARY, `### ${CABLE}\n\n| | Check | Measured |\n|---|---|---|\n${table}\n`, { flag: "a" });
}
process.exit(failed.length ? 1 : 0);
