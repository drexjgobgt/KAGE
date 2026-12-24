import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

const cmds = [];
let nextId = 2; // Page 1 already exists with id = 1

function addCmd(command, params) {
  cmds.push({ command, params });
}

function addPage(name, bg) {
  const id = nextId++;
  addCmd("page.add", { name });
  if (bg) addCmd("page.setBackground", { id, color: bg });
  return id;
}

function createFrame({ name, x, y, width, height, parent, props = {} }) {
  const id = nextId++;
  addCmd("frame.create", { name, x, y, width, height, ...(parent ? { parent } : {}), props });
  return id;
}

function rect({ name, x, y, width, height, parent, props = {} }) {
  const id = nextId++;
  addCmd("shape.rectangle", { name, x, y, width, height, parent, props });
  return id;
}

function circle({ name, x, y, size, parent, props = {} }) {
  const id = nextId++;
  addCmd("shape.ellipse", { name, x, y, width: size, height: size, parent, props });
  return id;
}

function vector({ name, x, y, path: d, closed = true, parent, props = {} }) {
  const id = nextId++;
  addCmd("vector.create", { name, x, y, path: d, closed, parent, props });
  return id;
}

function text({ name, characters, x, y, width, parent, props = {} }) {
  const id = nextId++;
  addCmd("text.create", {
    name,
    characters,
    x,
    y,
    ...(width ? { width } : {}),
    parent,
    props,
  });
  return id;
}

const C = {
  bg: "#0A0908",
  sidebar: "#0D0B0A",
  surface: "#12100E",
  elevated: "#1A1715",
  slash: "#161311",
  divider: "#282320",
  borderControl: "#6E655E",
  text: "#F3ECE4",
  textSecondary: "#B5AA9F",
  textMuted: "#94897E",
  accent: "#E6C29F",
  rec: "#C92A32",
  recBright: "#E5484D",
  recText: "#FF6B6F",
  ok: "#4ADE80",
  warn: "#F5B971",
  white: "#FFFFFF",
};

// =========================================================================
// PAGE 1: Brand & Logo
// =========================================================================
addCmd("page.rename", { name: "Brand & Logo" });
addCmd("page.setBackground", { id: 1, color: "#070605" });

// 1024x1024 App Icon
const iconFrame = createFrame({
  name: "KAGE-Icon-1024",
  x: 0,
  y: 0,
  width: 1024,
  height: 1024,
  props: {
    fill: C.bg,
    cornerRadius: 224,
    stroke: C.divider,
    strokeWeight: 14,
    strokeAlign: "inside",
    clip: true,
  },
});

// Subtle diagonal plane split (Reference Image 2 homage)
vector({
  name: "DiagonalSurface",
  x: 0,
  y: 0,
  path: "M 560 0 L 1024 0 L 1024 1024 L 220 1024 Z",
  parent: iconFrame,
  props: { fill: C.surface },
});

// Thin structural diagonal hairline
vector({
  name: "DiagonalSeam",
  x: 0,
  y: 0,
  path: "M 556 0 L 564 0 L 224 1024 L 216 1024 Z",
  parent: iconFrame,
  props: { fill: C.divider },
});

// KAGE "K" Monogram: sharp spine + diagonal champagne blades + crimson aperture
vector({
  name: "K-Spine",
  x: 236,
  y: 196,
  path: "M 0 0 L 116 0 L 116 632 L 0 632 Z",
  parent: iconFrame,
  props: { fill: C.text },
});

vector({
  name: "K-UpperBlade",
  x: 352,
  y: 196,
  path: "M 0 316 L 324 0 L 464 0 L 122 334 Z",
  parent: iconFrame,
  props: { fill: C.accent },
});

vector({
  name: "K-LowerBlade",
  x: 352,
  y: 478,
  path: "M 122 0 L 464 350 L 320 350 L 0 34 Z",
  parent: iconFrame,
  props: { fill: C.accent },
});

circle({
  name: "K-RecAperture",
  x: 686,
  y: 452,
  size: 120,
  parent: iconFrame,
  props: { fill: C.recBright },
});

// Brand Wordmark & Palette Sheet
const wordmarkFrame = createFrame({
  name: "KAGE-Wordmark",
  x: 1120,
  y: 0,
  width: 1080,
  height: 360,
  props: {
    fill: C.bg,
    cornerRadius: 24,
    stroke: C.divider,
    strokeWeight: 2,
  },
});

// Mini icon inside wordmark
const miniBox = createFrame({
  name: "MiniMark",
  x: 64,
  y: 64,
  width: 128,
  height: 128,
  parent: wordmarkFrame,
  props: { fill: C.surface, cornerRadius: 28, stroke: C.divider, strokeWeight: 2 },
});
vector({ name: "MiniSpine", x: 30, y: 26, path: "M 0 0 L 15 0 L 15 76 L 0 76 Z", parent: miniBox, props: { fill: C.text } });
vector({ name: "MiniUp", x: 45, y: 26, path: "M 0 38 L 38 0 L 55 0 L 13 42 Z", parent: miniBox, props: { fill: C.accent } });
vector({ name: "MiniDown", x: 45, y: 60, path: "M 13 0 L 55 42 L 38 42 L 0 4 Z", parent: miniBox, props: { fill: C.accent } });
circle({ name: "MiniRec", x: 84, y: 56, size: 16, parent: miniBox, props: { fill: C.rec } });

text({
  name: "WordmarkTitle",
  characters: "K A G E",
  x: 224,
  y: 66,
  parent: wordmarkFrame,
  props: { fontFamily: "Instrument Serif", fontSize: 68, fill: C.text, letterSpacing: 10 },
});
text({
  name: "WordmarkSub",
  characters: "INSTANT REPLAY & DIRECT CAPTURE STUDIO",
  x: 228,
  y: 158,
  parent: wordmarkFrame,
  props: { fontFamily: "Inter", fontSize: 13, fill: C.textSecondary, letterSpacing: 3 },
});

const swatches = [
  { hex: "#0A0908", label: "Obsidian" },
  { hex: "#12100E", label: "Charcoal" },
  { hex: "#E6C29F", label: "Champagne" },
  { hex: "#C92A32", label: "Crimson REC" },
  { hex: "#F3ECE4", label: "Warm Ivory" },
];
swatches.forEach((sw, i) => {
  const sx = 64 + i * 192;
  rect({
    name: `Swatch-${sw.label}`,
    x: sx,
    y: 236,
    width: 172,
    height: 64,
    parent: wordmarkFrame,
    props: { fill: sw.hex, cornerRadius: 10, stroke: C.divider, strokeWeight: 1.5 },
  });
  text({
    name: `SwatchLabel-${sw.label}`,
    characters: `${sw.label}  ${sw.hex}`,
    x: sx,
    y: 310,
    parent: wordmarkFrame,
    props: { fontFamily: "Inter", fontSize: 11, fill: C.textSecondary },
  });
});

// =========================================================================
// PAGE 2: Desktop Screens
// =========================================================================
const screensPage = addPage("Desktop Screens", "#050504");

function buildShell(frameName, xOffset, activeNav, opts = {}) {
  const root = createFrame({
    name: frameName,
    x: xOffset,
    y: 0,
    width: 1280,
    height: 820,
    parent: screensPage,
    props: { fill: C.bg, clip: true },
  });

  // 36px Frameless TitleBar
  const titlebar = createFrame({
    name: "TitleBar",
    x: 0,
    y: 0,
    width: 1280,
    height: 36,
    parent: root,
    props: { fill: C.bg },
  });
  rect({ name: "TitleDivider", x: 0, y: 35, width: 1280, height: 1, parent: titlebar, props: { fill: C.divider } });
  rect({ name: "MiniK", x: 16, y: 10, width: 14, height: 16, parent: titlebar, props: { fill: C.accent, cornerRadius: 3 } });
  text({ name: "AppTitle", characters: "KAGE Studio", x: 38, y: 10, parent: titlebar, props: { fontFamily: "Inter", fontSize: 12, fill: C.text } });
  text({
    name: "EncoderBadge",
    characters: opts.recording ? "DIRECT REC  1080p60  NVENC" : "NVENC H.264  1080p60  GAME MODE",
    x: 138,
    y: 11,
    parent: titlebar,
    props: { fontFamily: "Inter", fontSize: 11, fill: opts.recording ? C.recText : C.textMuted },
  });
  text({ name: "WinCtrls", characters: "Pin    _    []    x", x: 1164, y: 10, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C.textSecondary } });

  // 220px Sidebar
  const sidebar = createFrame({
    name: "Sidebar",
    x: 0,
    y: 36,
    width: 220,
    height: 720,
    parent: root,
    props: { fill: C.sidebar },
  });
  rect({ name: "SideBorder", x: 219, y: 0, width: 1, height: 720, parent: sidebar, props: { fill: C.divider } });

  text({ name: "BrandHeader", characters: "KAGE", x: 24, y: 24, parent: sidebar, props: { fontFamily: "Playfair Display", fontSize: 28, fill: C.text, letterSpacing: 4 } });
  text({ name: "BrandVer", characters: "v2.0  LOCAL ONLY", x: 25, y: 60, parent: sidebar, props: { fontFamily: "Inter", fontSize: 10, fill: C.textMuted, letterSpacing: 1.5 } });

  const navs = ["Studio", "Library", "Profiles", "Telemetry", "Settings"];
  navs.forEach((label, idx) => {
    const ny = 108 + idx * 44;
    const isActive = label === activeNav;
    if (isActive) {
      rect({
        name: `NavActive-${label}`,
        x: 14,
        y: ny,
        width: 192,
        height: 36,
        parent: sidebar,
        props: { fill: C.elevated, cornerRadius: 8, stroke: C.divider, strokeWeight: 1 },
      });
      rect({
        name: `NavIndicator-${label}`,
        x: 14,
        y: ny + 8,
        width: 3,
        height: 20,
        parent: sidebar,
        props: { fill: C.accent, cornerRadius: 2 },
      });
    }
    text({
      name: `NavText-${label}`,
      characters: label,
      x: 32,
      y: ny + 10,
      parent: sidebar,
      props: { fontFamily: "Inter", fontSize: 13, fill: isActive ? C.accent : C.textSecondary },
    });
  });

  // Sidebar Hardware Footprint Box
  const hwBox = createFrame({
    name: "HardwareCard",
    x: 14,
    y: 608,
    width: 192,
    height: 92,
    parent: sidebar,
    props: { fill: C.surface, cornerRadius: 10, stroke: C.divider, strokeWeight: 1 },
  });
  text({ name: "HwTitle", characters: "NVIDIA NVENC", x: 14, y: 12, parent: hwBox, props: { fontFamily: "Inter", fontSize: 11, fill: C.text } });
  text({ name: "HwRam", characters: "Process RSS: 114 MB", x: 14, y: 34, parent: hwBox, props: { fontFamily: "Inter", fontSize: 11, fill: C.textSecondary } });
  text({
    name: "HwRing",
    characters: opts.recording ? "Disk Stream: 124.8 MB" : "Ring Buffer: 88.2 MB",
    x: 14,
    y: 54,
    parent: hwBox,
    props: { fontFamily: "Inter", fontSize: 11, fill: opts.recording ? C.recText : C.textMuted },
  });

  // 64px Bottom Transport Bar
  const transport = createFrame({
    name: "TransportBar",
    x: 0,
    y: 756,
    width: 1280,
    height: 64,
    parent: root,
    props: { fill: C.surface },
  });
  rect({ name: "TransDivider", x: 0, y: 0, width: 1280, height: 1, parent: transport, props: { fill: C.divider } });
  circle({ name: "TransDot", x: 24, y: 27, size: 10, parent: transport, props: { fill: opts.recording ? C.recBright : C.ok } });
  text({
    name: "TransState",
    characters: opts.recording ? "Recording MP4  00:42" : "Buffer Armed  58.4 / 60s",
    x: 44,
    y: 23,
    parent: transport,
    props: { fontFamily: "Inter", fontSize: 13, fill: C.text },
  });
  rect({ name: "ProgressBg", x: 236, y: 29, width: 220, height: 6, parent: transport, props: { fill: C.divider, cornerRadius: 3 } });
  rect({
    name: "ProgressFill",
    x: 236,
    y: 29,
    width: opts.recording ? 220 : 206,
    height: 6,
    parent: transport,
    props: { fill: opts.recording ? C.recBright : C.accent, cornerRadius: 3 },
  });

  // Quick Transport Buttons
  rect({ name: "TBtnSave", x: 520, y: 14, width: 148, height: 36, parent: transport, props: { fill: C.accent, cornerRadius: 18 } });
  text({ name: "TBtnSaveTxt", characters: "Save Replay  Alt+C", x: 538, y: 24, parent: transport, props: { fontFamily: "Inter", fontSize: 12, fill: C.bg } });

  rect({
    name: "TBtnRec",
    x: 680,
    y: 14,
    width: 152,
    height: 36,
    parent: transport,
    props: {
      fill: opts.recording ? C.rec : C.elevated,
      cornerRadius: 6,
      stroke: opts.recording ? C.recBright : C.rec,
      strokeWeight: 1.5,
    },
  });
  text({
    name: "TBtnRecTxt",
    characters: opts.recording ? "STOP REC  00:42" : "REC  Alt+R",
    x: opts.recording ? 702 : 722,
    y: 24,
    parent: transport,
    props: { fontFamily: "Inter", fontSize: 12, fill: opts.recording ? C.white : C.recText },
  });

  text({ name: "TransAudio", characters: "Game 100%   |   Mic Off   |   Folder", x: 1030, y: 24, parent: transport, props: { fontFamily: "Inter", fontSize: 12, fill: C.textSecondary } });

  return root;
}

// ---------------- Screen 1: Studio Armed ----------------
const s1 = buildShell("01-Studio-Armed", 0, "Studio", { recording: false });
const s1Main = createFrame({ name: "MainStudio", x: 220, y: 36, width: 1060, height: 720, parent: s1, props: { fill: C.bg } });

// Double-Bezel Hero Deck
const heroOuter = createFrame({
  name: "HeroOuterBezel",
  x: 28,
  y: 22,
  width: 1004,
  height: 360,
  parent: s1Main,
  props: { fill: C.elevated, cornerRadius: 16, stroke: C.divider, strokeWeight: 1 },
});
const heroInner = createFrame({
  name: "HeroInnerCore",
  x: 6,
  y: 6,
  width: 992,
  height: 348,
  parent: heroOuter,
  props: { fill: C.surface, cornerRadius: 12, clip: true },
});
// Diagonal slash geometric motif on right side (LAST inspiration)
vector({
  name: "HeroSlashBg",
  x: 560,
  y: 0,
  path: "M 180 0 L 432 0 L 432 348 L 0 348 Z",
  parent: heroInner,
  props: { fill: C.slash },
});
vector({
  name: "HeroSlashSeam",
  x: 558,
  y: 0,
  path: "M 180 0 L 182 0 L 2 348 L 0 348 Z",
  parent: heroInner,
  props: { fill: C.divider },
});

circle({ name: "StatusDot", x: 32, y: 31, size: 8, parent: heroInner, props: { fill: C.ok } });
text({
  name: "StatusLine",
  characters: "BUFFER ARMED  ·  60S ROLLING  ·  GAME MODE 1080P60",
  x: 48,
  y: 28,
  parent: heroInner,
  props: { fontFamily: "Inter", fontSize: 11, fill: C.textSecondary, letterSpacing: 1.5 },
});
text({
  name: "HeroHeadline",
  characters: "Shadow buffer armed.",
  x: 32,
  y: 60,
  parent: heroInner,
  props: { fontFamily: "Playfair Display", fontSize: 48, fill: C.text },
});
text({
  name: "HeroSub",
  characters: "58.4s cached in GPU-encoded memory. Flush instantly with Alt + C or start direct MP4 streaming with Alt + R.",
  x: 32,
  y: 128,
  width: 680,
  parent: heroInner,
  props: { fontFamily: "Inter", fontSize: 14, fill: C.textSecondary },
});

// Action Row
rect({ name: "BtnSavePrimary", x: 32, y: 186, width: 196, height: 46, parent: heroInner, props: { fill: C.accent, cornerRadius: 23 } });
text({ name: "BtnSaveLabel", characters: "Save Replay  Alt+C", x: 64, y: 201, parent: heroInner, props: { fontFamily: "Inter", fontSize: 14, fill: C.bg } });

const segBox = createFrame({
  name: "DurationSeg",
  x: 242,
  y: 186,
  width: 224,
  height: 46,
  parent: heroInner,
  props: { fill: C.elevated, cornerRadius: 8, stroke: C.divider, strokeWeight: 1 },
});
["15s", "30s", "60s", "Full"].forEach((d, idx) => {
  const dx = 6 + idx * 53;
  if (d === "60s") {
    rect({ name: "SegActive", x: dx, y: 5, width: 50, height: 36, parent: segBox, props: { fill: C.accent, cornerRadius: 6 } });
  }
  text({ name: `Seg-${d}`, characters: d, x: dx + 14, y: 15, parent: segBox, props: { fontFamily: "Inter", fontSize: 12, fill: d === "60s" ? C.bg : C.textSecondary } });
});

rect({ name: "BtnRecTactical", x: 482, y: 186, width: 168, height: 46, parent: heroInner, props: { fill: C.elevated, cornerRadius: 6, stroke: C.rec, strokeWeight: 1.5 } });
circle({ name: "BtnRecDot", x: 502, y: 204, size: 10, parent: heroInner, props: { fill: C.recBright } });
text({ name: "BtnRecLabel", characters: "REC  Alt+R", x: 522, y: 201, parent: heroInner, props: { fontFamily: "Inter", fontSize: 13, fill: C.recText } });

rect({ name: "BtnDisarm", x: 664, y: 186, width: 112, height: 46, parent: heroInner, props: { fill: C.surface, cornerRadius: 8, stroke: C.borderControl, strokeWeight: 1 } });
text({ name: "BtnDisarmLabel", characters: "Disarm", x: 696, y: 201, parent: heroInner, props: { fontFamily: "Inter", fontSize: 13, fill: C.text } });

// Audio Mix Strip inside Hero
rect({ name: "AudioRule", x: 32, y: 264, width: 928, height: 1, parent: heroInner, props: { fill: C.divider } });
text({ name: "GameVolTxt", characters: "Game Audio  100%", x: 32, y: 288, parent: heroInner, props: { fontFamily: "Inter", fontSize: 12, fill: C.textSecondary } });
rect({ name: "GameBarBg", x: 156, y: 293, width: 220, height: 6, parent: heroInner, props: { fill: C.divider, cornerRadius: 3 } });
rect({ name: "GameBarFill", x: 156, y: 293, width: 220, height: 6, parent: heroInner, props: { fill: C.accent, cornerRadius: 3 } });

text({ name: "MicVolTxt", characters: "Microphone  Off", x: 428, y: 288, parent: heroInner, props: { fontFamily: "Inter", fontSize: 12, fill: C.textMuted } });
rect({ name: "MicBarBg", x: 544, y: 293, width: 180, height: 6, parent: heroInner, props: { fill: C.divider, cornerRadius: 3 } });
text({ name: "DiskFreeTxt", characters: "Disk Free: 184.2 GB", x: 826, y: 288, parent: heroInner, props: { fontFamily: "Inter", fontSize: 12, fill: C.textSecondary } });

// Recent Captures Section
text({ name: "RecentHeading", characters: "Recent Captures", x: 28, y: 408, parent: s1Main, props: { fontFamily: "Playfair Display", fontSize: 26, fill: C.text } });
text({ name: "RecentLink", characters: "Open Library", x: 944, y: 416, parent: s1Main, props: { fontFamily: "Inter", fontSize: 13, fill: C.accent } });

const sampleClips = [
  { title: "KAGE Replay 13:24", meta: "cs2 · 58.2s · 44.1 MB", dur: "00:58" },
  { title: "KAGE Rec 12:51", meta: "Direct MP4 · 02:14 · 198 MB", dur: "02:14" },
  { title: "KAGE Replay 11:18", meta: "valorant · 30.0s · 22.8 MB", dur: "00:30" },
  { title: "KAGE Replay 10:02", meta: "cs2 · 60.0s · 46.4 MB", dur: "01:00" },
];
sampleClips.forEach((c, idx) => {
  const cx = 28 + idx * 255;
  const cardOuter = createFrame({
    name: `ClipOuter-${idx}`,
    x: cx,
    y: 454,
    width: 240,
    height: 232,
    parent: s1Main,
    props: { fill: C.elevated, cornerRadius: 14, stroke: C.divider, strokeWeight: 1 },
  });
  const cardInner = createFrame({
    name: `ClipInner-${idx}`,
    x: 4,
    y: 4,
    width: 232,
    height: 224,
    parent: cardOuter,
    props: { fill: C.surface, cornerRadius: 10 },
  });
  rect({ name: `Thumb-${idx}`, x: 8, y: 8, width: 216, height: 122, parent: cardInner, props: { fill: "#1D1916", cornerRadius: 8 } });
  rect({ name: `DurBadge-${idx}`, x: 170, y: 100, width: 46, height: 22, parent: cardInner, props: { fill: C.bg, cornerRadius: 4 } });
  text({ name: `DurTxt-${idx}`, characters: c.dur, x: 178, y: 105, parent: cardInner, props: { fontFamily: "Inter", fontSize: 11, fill: C.text } });
  text({ name: `ClipTitle-${idx}`, characters: c.title, x: 12, y: 144, parent: cardInner, props: { fontFamily: "Inter", fontSize: 13, fill: C.text } });
  text({ name: `ClipMeta-${idx}`, characters: c.meta, x: 12, y: 168, parent: cardInner, props: { fontFamily: "Inter", fontSize: 11, fill: C.textMuted } });
});

// ---------------- Screen 2: Studio Active Recording (Alt+R) ----------------
const s2 = buildShell("02-Studio-Recording", 1360, "Studio", { recording: true });
const s2Main = createFrame({ name: "MainRec", x: 220, y: 36, width: 1060, height: 720, parent: s2, props: { fill: C.bg } });
const recOuter = createFrame({
  name: "RecHeroOuter",
  x: 28,
  y: 22,
  width: 1004,
  height: 360,
  parent: s2Main,
  props: { fill: C.elevated, cornerRadius: 16, stroke: C.rec, strokeWeight: 1.5 },
});
const recInner = createFrame({
  name: "RecHeroInner",
  x: 6,
  y: 6,
  width: 992,
  height: 348,
  parent: recOuter,
  props: { fill: C.surface, cornerRadius: 12, clip: true },
});
circle({ name: "RecLiveDot", x: 32, y: 31, size: 10, parent: recInner, props: { fill: C.recBright } });
text({
  name: "RecStatusLine",
  characters: "DIRECT STREAMING TO MP4  ·  0 MB EXTRA RING RAM  ·  ALT+C REPLAY STILL ARMED",
  x: 50,
  y: 28,
  parent: recInner,
  props: { fontFamily: "Inter", fontSize: 11, fill: C.recText, letterSpacing: 1.3 },
});
text({
  name: "RecHeadline",
  characters: "Recording live  00:42",
  x: 32,
  y: 60,
  parent: recInner,
  props: { fontFamily: "Playfair Display", fontSize: 48, fill: C.text },
});
text({
  name: "RecSub",
  characters: "Streaming encoded H.264 + AAC frames straight to KAGE_Rec_2026-11-25.mp4 (124.8 MB written).",
  x: 32,
  y: 128,
  width: 720,
  parent: recInner,
  props: { fontFamily: "Inter", fontSize: 14, fill: C.textSecondary },
});
rect({ name: "BtnStopRec", x: 32, y: 186, width: 210, height: 46, parent: recInner, props: { fill: C.rec, cornerRadius: 6 } });
text({ name: "BtnStopTxt", characters: "STOP RECORDING  Alt+R", x: 56, y: 201, parent: recInner, props: { fontFamily: "Inter", fontSize: 13, fill: C.white } });
rect({ name: "BtnSaveAlso", x: 256, y: 186, width: 184, height: 46, parent: recInner, props: { fill: C.accent, cornerRadius: 23 } });
text({ name: "BtnSaveAlsoTxt", characters: "Save Replay  Alt+C", x: 284, y: 201, parent: recInner, props: { fontFamily: "Inter", fontSize: 13, fill: C.bg } });

// ---------------- Screen 3: Library & Trimmer Modal ----------------
const s3 = buildShell("03-Library-Trimmer", 2720, "Library", { recording: false });
const s3Main = createFrame({ name: "MainLib", x: 220, y: 36, width: 1060, height: 720, parent: s3, props: { fill: C.bg } });
text({ name: "LibTitle", characters: "Clip Library", x: 28, y: 24, parent: s3Main, props: { fontFamily: "Playfair Display", fontSize: 34, fill: C.text } });
rect({ name: "LibCardBg1", x: 28, y: 84, width: 320, height: 220, parent: s3Main, props: { fill: C.surface, cornerRadius: 12 } });
rect({ name: "LibCardBg2", x: 368, y: 84, width: 320, height: 220, parent: s3Main, props: { fill: C.surface, cornerRadius: 12 } });
rect({ name: "LibCardBg3", x: 708, y: 84, width: 320, height: 220, parent: s3Main, props: { fill: C.surface, cornerRadius: 12 } });

// Scrim + Modal
rect({ name: "Scrim", x: 0, y: 36, width: 1280, height: 784, parent: s3, props: { fill: "#0A0908D8" } });
const modal = createFrame({
  name: "TrimmerModal",
  x: 180,
  y: 90,
  width: 920,
  height: 640,
  parent: s3,
  props: { fill: C.surface, cornerRadius: 16, stroke: C.divider, strokeWeight: 1.5 },
});
text({ name: "TrimTitle", characters: "KAGE_Replay_2026-11-25_13-24-08.mp4", x: 28, y: 22, parent: modal, props: { fontFamily: "Inter", fontSize: 15, fill: C.text } });
text({ name: "TrimClose", characters: "Esc  Close", x: 828, y: 22, parent: modal, props: { fontFamily: "Inter", fontSize: 12, fill: C.textSecondary } });
rect({ name: "VideoCanvas", x: 28, y: 64, width: 864, height: 420, parent: modal, props: { fill: "#050504", cornerRadius: 10, stroke: C.divider, strokeWeight: 1 } });
text({ name: "VideoCenter", characters: "LOSSLESS KEYFRAME PREVIEW", x: 342, y: 264, parent: modal, props: { fontFamily: "Inter", fontSize: 12, fill: C.textMuted, letterSpacing: 1.5 } });
rect({ name: "TimelineTrack", x: 28, y: 506, width: 864, height: 10, parent: modal, props: { fill: C.divider, cornerRadius: 5 } });
rect({ name: "TimelineActive", x: 180, y: 506, width: 460, height: 10, parent: modal, props: { fill: C.accent, cornerRadius: 5 } });
rect({ name: "BtnTrimSave", x: 28, y: 556, width: 170, height: 42, parent: modal, props: { fill: C.accent, cornerRadius: 21 } });
text({ name: "BtnTrimTxt", characters: "Save Lossless Trim", x: 48, y: 570, parent: modal, props: { fontFamily: "Inter", fontSize: 13, fill: C.bg } });
rect({ name: "BtnSplit", x: 212, y: 556, width: 148, height: 42, parent: modal, props: { fill: C.elevated, cornerRadius: 8, stroke: C.borderControl, strokeWeight: 1 } });
text({ name: "BtnSplitTxt", characters: "Split at Playhead", x: 232, y: 570, parent: modal, props: { fontFamily: "Inter", fontSize: 12, fill: C.text } });

// ---------------- Screen 4: Settings & Hotkeys ----------------
const s4 = buildShell("04-Settings-Hotkeys", 4080, "Settings", { recording: false });
const s4Main = createFrame({ name: "MainSettings", x: 220, y: 36, width: 1060, height: 720, parent: s4, props: { fill: C.bg } });
text({ name: "SetTitle", characters: "Studio Settings", x: 28, y: 24, parent: s4Main, props: { fontFamily: "Playfair Display", fontSize: 34, fill: C.text } });
const hkPanel = createFrame({
  name: "HotkeysPanel",
  x: 28,
  y: 88,
  width: 488,
  height: 290,
  parent: s4Main,
  props: { fill: C.surface, cornerRadius: 14, stroke: C.divider, strokeWeight: 1 },
});
text({ name: "HkHeader", characters: "Global Shortcuts", x: 24, y: 22, parent: hkPanel, props: { fontFamily: "Inter", fontSize: 16, fill: C.text } });
[
  { label: "Save Instant Replay", key: "Alt+C", y: 74 },
  { label: "Start / Stop Recording", key: "Alt+R", y: 144 },
  { label: "Arm / Disarm Buffer", key: "Alt+Shift+C", y: 214 },
].forEach((hk, i) => {
  text({ name: `HkLbl-${i}`, characters: hk.label, x: 24, y: hk.y + 10, parent: hkPanel, props: { fontFamily: "Inter", fontSize: 13, fill: C.textSecondary } });
  rect({ name: `HkBox-${i}`, x: 300, y: hk.y, width: 164, height: 38, parent: hkPanel, props: { fill: C.elevated, cornerRadius: 8, stroke: C.borderControl, strokeWeight: 1 } });
  text({ name: `HkKey-${i}`, characters: hk.key, x: 332, y: hk.y + 11, parent: hkPanel, props: { fontFamily: "Inter", fontSize: 13, fill: C.accent } });
});

const storPanel = createFrame({
  name: "StoragePanel",
  x: 540,
  y: 88,
  width: 492,
  height: 290,
  parent: s4Main,
  props: { fill: C.surface, cornerRadius: 14, stroke: C.divider, strokeWeight: 1 },
});
text({ name: "StorHeader", characters: "Storage & Performance", x: 24, y: 22, parent: storPanel, props: { fontFamily: "Inter", fontSize: 16, fill: C.text } });
text({ name: "StorPath", characters: "Output Folder: %USERPROFILE%\\Videos\\KAGE", x: 24, y: 76, parent: storPanel, props: { fontFamily: "Inter", fontSize: 13, fill: C.textSecondary } });
text({ name: "StorGameMode", characters: "Game Mode: ON (1080p60 cap, speed-first MFT)", x: 24, y: 120, parent: storPanel, props: { fontFamily: "Inter", fontSize: 13, fill: C.textSecondary } });
text({ name: "StorPrivacy", characters: "Privacy Gate: Auto-pause when no game is focused", x: 24, y: 164, parent: storPanel, props: { fontFamily: "Inter", fontSize: 13, fill: C.textSecondary } });

// =========================================================================
// PAGE 3: UI Clarity v2.2 (Before / After for every changed screen)
// =========================================================================
const clarityPage = addPage("UI Clarity v2.2", "#050504");

const C2 = {
  ...C,
  okBg: "#101A14",
  warnBg: "#1B1610",
  recBg: "#241112",
  accentBg: "#241D15",
};

function buildClarityShell(frameName, xOffset, yOffset, activeNav, opts = {}) {
  const isAfter = Boolean(opts.after);
  const root = createFrame({
    name: frameName,
    x: xOffset,
    y: yOffset,
    width: 1280,
    height: 820,
    parent: clarityPage,
    props: { fill: C2.bg, clip: true },
  });

  // 38px TitleBar
  const titlebar = createFrame({
    name: `${frameName}-TitleBar`,
    x: 0,
    y: 0,
    width: 1280,
    height: 38,
    parent: root,
    props: { fill: C2.sidebar },
  });
  rect({ name: "TbDiv", x: 0, y: 37, width: 1280, height: 1, parent: titlebar, props: { fill: C2.divider } });
  text({ name: "TbBrand", characters: "KAGE STUDIO", x: 16, y: 12, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary, letterSpacing: 2 } });

  // Status pill in TitleBar
  const pillText = isAfter
    ? (opts.titlePill ?? "Replay On · 58s")
    : (opts.titlePill ?? "Armed 58s");
  rect({
    name: "TbPill",
    x: 124,
    y: 7,
    width: isAfter ? 128 : 104,
    height: 24,
    parent: titlebar,
    props: { fill: C2.okBg, cornerRadius: 6, stroke: C2.ok, strokeWeight: 1 },
  });
  circle({ name: "TbDot", x: 134, y: 16, size: 6, parent: titlebar, props: { fill: C2.ok } });
  text({ name: "TbPillTxt", characters: pillText, x: 146, y: 12, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.ok } });

  text({
    name: "TbSpec",
    characters: isAfter ? "1920x1080 · 60 fps · 12 Mbps" : "1920x1080 60fps",
    x: isAfter ? 266 : 242,
    y: 12,
    parent: titlebar,
    props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted },
  });

  // Version tag (BEFORE vs AFTER) in center-right of titlebar for design review clarity
  rect({
    name: "TagBadge",
    x: 820,
    y: 7,
    width: 170,
    height: 24,
    parent: titlebar,
    props: {
      fill: isAfter ? C2.accentBg : C2.warnBg,
      cornerRadius: 6,
      stroke: isAfter ? C2.accent : C2.warn,
      strokeWeight: 1,
    },
  });
  text({
    name: "TagTxt",
    characters: isAfter ? "AFTER · UI CLARITY v2.2" : "BEFORE · v2.1 AUDIT",
    x: 834,
    y: 12,
    parent: titlebar,
    props: { fontFamily: "Inter", fontSize: 10, fill: isAfter ? C2.accent : C2.warn, letterSpacing: 1 },
  });

  rect({ name: "TbFolder", x: 1030, y: 6, width: 100, height: 26, parent: titlebar, props: { fill: C2.surface, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "TbFolderTxt", characters: "Clips Folder", x: 1048, y: 12, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  text({ name: "TbWin", characters: "_    []    x", x: 1188, y: 11, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  // 204px Sidebar
  const sidebar = createFrame({
    name: `${frameName}-Sidebar`,
    x: 0,
    y: 38,
    width: 204,
    height: 714,
    parent: root,
    props: { fill: C2.sidebar },
  });
  rect({ name: "SbDiv", x: 203, y: 0, width: 1, height: 714, parent: sidebar, props: { fill: C2.divider } });
  rect({ name: "SbLogo", x: 14, y: 16, width: 32, height: 32, parent: sidebar, props: { fill: C2.surface, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "SbLogoK", characters: "K", x: 25, y: 22, parent: sidebar, props: { fontFamily: "Playfair Display", fontSize: 18, fill: C2.accent } });
  text({ name: "SbName", characters: "KAGE", x: 56, y: 14, parent: sidebar, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({
    name: "SbSub",
    characters: isAfter ? "INSTANT REPLAY" : "STUDIO ENGINE",
    x: 56,
    y: 38,
    parent: sidebar,
    props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1.4 },
  });

  const navs = ["Studio", "Library", "Profiles", "Telemetry", "Settings"];
  navs.forEach((label, idx) => {
    const ny = 72 + idx * 40;
    const active = label === activeNav;
    if (active) {
      rect({
        name: `NavAct-${label}`,
        x: 12,
        y: ny,
        width: 180,
        height: 34,
        parent: sidebar,
        props: { fill: C2.elevated, cornerRadius: 10, stroke: C2.borderControl, strokeWeight: 1 },
      });
    }
    text({
      name: `NavLbl-${label}`,
      characters: label,
      x: 28,
      y: ny + 9,
      parent: sidebar,
      props: { fontFamily: "Inter", fontSize: 13, fill: active ? C2.text : C2.textSecondary },
    });
    if (label === "Library") {
      rect({ name: "NavBadge", x: 158, y: ny + 7, width: 24, height: 20, parent: sidebar, props: { fill: C2.surface, cornerRadius: 5, stroke: C2.divider, strokeWeight: 1 } });
      text({ name: "NavBadgeTxt", characters: "4", x: 167, y: ny + 10, parent: sidebar, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
    }
  });

  // Active Config Card in Sidebar
  const cfgCard = createFrame({
    name: "SbConfigCard",
    x: 12,
    y: 292,
    width: 180,
    height: isAfter ? 86 : 48,
    parent: sidebar,
    props: { fill: C2.surface, cornerRadius: 10, stroke: isAfter && opts.needsRestart ? C2.warn : C2.divider, strokeWeight: 1 },
  });
  text({
    name: "SbCfgK",
    characters: isAfter ? "ACTIVE CONFIG" : "ACTIVE PROFILE",
    x: 12,
    y: 10,
    parent: cfgCard,
    props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1.2 },
  });
  text({
    name: "SbCfgV",
    characters: isAfter ? (opts.configSource ?? "Custom Settings") : "Default",
    x: 12,
    y: 25,
    parent: cfgCard,
    props: { fontFamily: "Inter", fontSize: 12, fill: C2.accent },
  });
  if (isAfter) {
    text({
      name: "SbCfgLive",
      characters: opts.liveSpec ?? "Live: 1080p · 60 fps · 12 Mbps",
      x: 12,
      y: 44,
      parent: cfgCard,
      props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary },
    });
    if (opts.needsRestart) {
      text({
        name: "SbCfgWarn",
        characters: "Restart needed to apply",
        x: 12,
        y: 62,
        parent: cfgCard,
        props: { fontFamily: "Inter", fontSize: 10, fill: C2.warn },
      });
    } else {
      text({
        name: "SbCfgOk",
        characters: "All settings live",
        x: 12,
        y: 62,
        parent: cfgCard,
        props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok },
      });
    }
  }

  // Bottom Hardware Card
  const hw = createFrame({
    name: "SbHwCard",
    x: 12,
    y: 590,
    width: 180,
    height: 112,
    parent: sidebar,
    props: { fill: C2.surface, cornerRadius: 12, stroke: C2.divider, strokeWeight: 1 },
  });
  const hwRows = isAfter
    ? [
        ["Encoder", "NVIDIA NVENC", C2.text],
        ["Buffer RAM", "88.2 MB", C2.textSecondary],
        ["App RAM", "36.4 MB", C2.textSecondary],
        ["Disk Free", "184.0 GB", C2.text],
      ]
    : [
        ["Encoder", "NVIDIA NVENC", C2.text],
        ["Ring RAM", "88.2 MB", C2.textSecondary],
        ["App RSS", "36.4 MB", C2.textSecondary],
        ["Disk Free", "184.0 GB", C2.text],
      ];
  hwRows.forEach(([k, v, col], idx) => {
    const ry = 12 + idx * 23;
    text({ name: `HwK-${idx}`, characters: k, x: 12, y: ry, parent: hw, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
    text({ name: `HwV-${idx}`, characters: v, x: 96, y: ry, parent: hw, props: { fontFamily: "Inter", fontSize: 11, fill: col } });
  });

  // 68px Bottom TransportBar
  const tb = createFrame({
    name: `${frameName}-TransportBar`,
    x: 0,
    y: 752,
    width: 1280,
    height: 68,
    parent: root,
    props: { fill: C2.sidebar },
  });
  rect({ name: "TrDiv", x: 0, y: 0, width: 1280, height: 1, parent: tb, props: { fill: C2.divider } });
  circle({ name: "TrDot", x: 18, y: 21, size: 8, parent: tb, props: { fill: C2.ok } });
  text({
    name: "TrMain",
    characters: isAfter ? "Replay Buffer On · 58s / 60s (97%)" : "Buffer 58s / 60s (97%)",
    x: 34,
    y: 17,
    parent: tb,
    props: { fontFamily: "Inter", fontSize: 12, fill: C2.text },
  });
  text({
    name: "TrSub",
    characters: isAfter ? "60 fps · 12 Mbps · Buffer RAM 88.2 MB" : "60 fps / 12 Mbps / Ring 88.2 MB",
    x: 34,
    y: 38,
    parent: tb,
    props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted },
  });

  rect({ name: "TrSave", x: 800, y: 16, width: 162, height: 36, parent: tb, props: { fill: C2.accent, cornerRadius: 18 } });
  text({ name: "TrSaveTxt", characters: "Save Replay  Alt+C", x: 820, y: 26, parent: tb, props: { fontFamily: "Inter", fontSize: 12, fill: C2.bg } });

  rect({ name: "TrRec", x: 974, y: 16, width: 116, height: 36, parent: tb, props: { fill: "#1A1212", cornerRadius: 6, stroke: C2.rec, strokeWeight: 1 } });
  text({ name: "TrRecTxt", characters: "REC  Alt+R", x: 996, y: 26, parent: tb, props: { fontFamily: "Inter", fontSize: 12, fill: C2.recText } });

  rect({ name: "TrTog", x: 1102, y: 16, width: 162, height: 36, parent: tb, props: { fill: C2.surface, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({
    name: "TrTogTxt",
    characters: isAfter ? "Buffer Off  Alt+Shift+C" : "Disarm  Alt+Shift+C",
    x: 1116,
    y: 26,
    parent: tb,
    props: { fontFamily: "Inter", fontSize: 11, fill: C2.text },
  });

  const main = createFrame({
    name: `${frameName}-Main`,
    x: 204,
    y: 38,
    width: 1076,
    height: 714,
    parent: root,
    props: { fill: C2.bg, clip: true },
  });

  return { root, main };
}

// Helper for a double-bezel card inside clarity frames
function bezelCard(parent, name, x, y, width, height, opts = {}) {
  const outer = createFrame({
    name: `${name}-Outer`,
    x,
    y,
    width,
    height,
    parent,
    props: { fill: C2.elevated, cornerRadius: 16, stroke: opts.outerStroke ?? C2.divider, strokeWeight: 1 },
  });
  const inner = createFrame({
    name: `${name}-Inner`,
    x: 6,
    y: 6,
    width: width - 12,
    height: height - 12,
    parent: outer,
    props: { fill: C2.surface, cornerRadius: 12, stroke: opts.innerStroke ?? C2.divider, strokeWeight: 1, clip: true },
  });
  return inner;
}

// =========================================================================
// PAIR 1: STUDIO (Before vs After)
// =========================================================================
{
  // BEFORE
  const { main } = buildClarityShell("01-Studio-Before", 0, 0, "Studio", { after: false });
  const hero = bezelCard(main, "S1B-Hero", 24, 20, 1028, 354);
  text({ name: "S1B-Meta", characters: "NVIDIA NVENC H.264 / 1920x1080 60fps / 12 Mbps", x: 24, y: 20, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent, letterSpacing: 1.5 } });
  text({ name: "S1B-Title", characters: "Shadow Buffer Armed", x: 24, y: 46, parent: hero, props: { fontFamily: "Playfair Display", fontSize: 40, fill: C2.text } });
  text({ name: "S1B-Sub", characters: "0:58 cached across 3480 packets (88.2 MB RAM, 60.0 fps).  [Jargon: packets, Shadow Buffer]", x: 24, y: 100, parent: hero, props: { fontFamily: "Inter", fontSize: 13, fill: C2.textSecondary } });

  rect({ name: "S1B-C1", x: 24, y: 146, width: 478, height: 168, parent: hero, props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "S1B-C1T", characters: "Rolling Replay Window", x: 40, y: 162, parent: hero, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });
  text({ name: "S1B-C1V", characters: "0:58 / 1:00 (97%)", x: 376, y: 162, parent: hero, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "S1B-Pbg", x: 40, y: 190, width: 446, height: 8, parent: hero, props: { fill: C2.elevated, cornerRadius: 4 } });
  rect({ name: "S1B-Pf", x: 40, y: 190, width: 428, height: 8, parent: hero, props: { fill: C2.accent, cornerRadius: 4 } });
  text({ name: "S1B-C1M", characters: "Ring RAM: 88.2 MB                                         Capture: 60.0 fps", x: 40, y: 210, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
  rect({ name: "S1B-Btn1", x: 40, y: 262, width: 130, height: 34, parent: hero, props: { fill: C2.accent, cornerRadius: 17 } });
  text({ name: "S1B-Btn1T", characters: "Save Full  Alt+C", x: 56, y: 271, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });
  rect({ name: "S1B-Btn2", x: 416, y: 262, width: 70, height: 34, parent: hero, props: { fill: C2.surface, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "S1B-Btn2T", characters: "Disarm", x: 432, y: 271, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });

  rect({ name: "S1B-C2", x: 514, y: 146, width: 478, height: 168, parent: hero, props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "S1B-C2T", characters: "Direct MP4 Recording", x: 530, y: 162, parent: hero, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });
  text({ name: "S1B-C2M", characters: "Writes directly to disk with 0 ring RAM", x: 530, y: 210, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
  text({ name: "S1B-C2N", characters: "Works from Idle or while Armed", x: 530, y: 271, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  // Issue Callout box at bottom of Before
  rect({ name: "S1B-Notes", x: 24, y: 402, width: 1028, height: 140, parent: main, props: { fill: C2.warnBg, cornerRadius: 12, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "S1B-NH", characters: "AUDIT FINDINGS ON STUDIO VIEW", x: 44, y: 420, parent: main, props: { fontFamily: "Inter", fontSize: 11, fill: C2.warn, letterSpacing: 1.4 } });
  text({ name: "S1B-N1", characters: "1. Four names for one feature: Shadow Buffer, Rolling Replay Window, Ring RAM, Arm/Disarm.", x: 44, y: 446, parent: main, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "S1B-N2", characters: "2. Jargon in hero subtitle (3480 packets, 0 ring RAM) and no active config source or restart banner.", x: 44, y: 470, parent: main, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "S1B-N3", characters: "3. No integrated-GPU Game Mode recommendation; Save Replay buttons silently disabled with no reason.", x: 44, y: 494, parent: main, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });

  // AFTER
  const { main: mAfter } = buildClarityShell("01-Studio-After", 0, 880, "Studio", {
    after: true,
    configSource: "Profile: Competitive",
    liveSpec: "Live: 1080p · 60 fps · 12 Mbps",
    needsRestart: true,
  });

  // iGPU Recommendation Banner
  rect({ name: "S1A-Igpu", x: 24, y: 18, width: 1028, height: 50, parent: mAfter, props: { fill: C2.warnBg, cornerRadius: 12, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "S1A-IgpuT", characters: "Integrated GPU detected: turn on Game Mode to reduce FPS impact in games (Intel Iris Xe Graphics).", x: 42, y: 36, parent: mAfter, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "S1A-IgpuBtn", x: 874, y: 27, width: 162, height: 32, parent: mAfter, props: { fill: C2.accent, cornerRadius: 16 } });
  text({ name: "S1A-IgpuBtnT", characters: "Turn On Game Mode", x: 894, y: 36, parent: mAfter, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });

  // Pending Restart Banner
  rect({ name: "S1A-Rst", x: 24, y: 78, width: 1028, height: 48, parent: mAfter, props: { fill: C2.accentBg, cornerRadius: 12, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "S1A-RstT", characters: "Restart Engine to apply changes: Bitrate (12 -> 25 Mbps), Codec (H.264 -> HEVC). Live now: 1080p 60 fps 12 Mbps.", x: 42, y: 95, parent: mAfter, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "S1A-RstBtn", x: 904, y: 86, width: 132, height: 32, parent: mAfter, props: { fill: C2.accent, cornerRadius: 16 } });
  text({ name: "S1A-RstBtnT", characters: "Restart Engine", x: 928, y: 95, parent: mAfter, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });

  // Hero Deck
  const heroA = bezelCard(mAfter, "S1A-Hero", 24, 138, 1028, 360);
  text({ name: "S1A-Meta", characters: "NVIDIA NVENC H.264 · LIVE: 1920x1080 · 60 FPS · 12 MBPS", x: 24, y: 20, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent, letterSpacing: 1.4 } });
  rect({ name: "S1A-SrcPill", x: 486, y: 14, width: 160, height: 24, parent: heroA, props: { fill: C2.accentBg, cornerRadius: 6, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "S1A-SrcTxt", characters: "Profile: Competitive", x: 500, y: 19, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  text({ name: "S1A-Title", characters: "Replay Buffer On", x: 24, y: 48, parent: heroA, props: { fontFamily: "Playfair Display", fontSize: 40, fill: C2.text } });
  text({ name: "S1A-Sub", characters: "Last 0:58 ready in memory (88.2 MB Buffer RAM at 60 fps). Press Alt+C to save an Instant Replay.", x: 24, y: 102, parent: heroA, props: { fontFamily: "Inter", fontSize: 13, fill: C2.textSecondary } });

  // Card 1: Replay Buffer
  rect({ name: "S1A-C1", x: 24, y: 146, width: 478, height: 176, parent: heroA, props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "S1A-C1T", characters: "Replay Buffer", x: 40, y: 162, parent: heroA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "S1A-C1On", x: 132, y: 159, width: 34, height: 20, parent: heroA, props: { fill: C2.okBg, cornerRadius: 4, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "S1A-C1OnT", characters: "ON", x: 141, y: 162, parent: heroA, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok } });
  text({ name: "S1A-C1V", characters: "0:58 / 1:00 (97%)", x: 376, y: 162, parent: heroA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "S1A-Pbg", x: 40, y: 192, width: 446, height: 8, parent: heroA, props: { fill: C2.elevated, cornerRadius: 4 } });
  rect({ name: "S1A-Pf", x: 40, y: 192, width: 428, height: 8, parent: heroA, props: { fill: C2.accent, cornerRadius: 4 } });
  text({ name: "S1A-C1M", characters: "Buffer RAM: 88.2 MB                                       Live: 60.0 fps", x: 40, y: 212, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
  rect({ name: "S1A-Btn1", x: 40, y: 266, width: 142, height: 34, parent: heroA, props: { fill: C2.accent, cornerRadius: 17 } });
  text({ name: "S1A-Btn1T", characters: "Save Replay  Alt+C", x: 54, y: 275, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });
  rect({ name: "S1A-Btn15", x: 190, y: 266, width: 64, height: 34, parent: heroA, props: { fill: C2.elevated, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "S1A-Btn15T", characters: "Last 15s", x: 200, y: 275, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  rect({ name: "S1A-Btn30", x: 262, y: 266, width: 64, height: 34, parent: heroA, props: { fill: C2.elevated, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "S1A-Btn30T", characters: "Last 30s", x: 272, y: 275, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  rect({ name: "S1A-BtnOff", x: 404, y: 266, width: 82, height: 34, parent: heroA, props: { fill: C2.surface, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "S1A-BtnOffT", characters: "Turn Off", x: 422, y: 275, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });

  // Card 2: Continuous Recording
  rect({ name: "S1A-C2", x: 514, y: 146, width: 478, height: 176, parent: heroA, props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "S1A-C2T", characters: "Continuous Recording", x: 530, y: 162, parent: heroA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "S1A-C2M", characters: "Records straight to an MP4 file on disk without using Buffer RAM", x: 530, y: 212, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
  text({ name: "S1A-C2N", characters: "Works whether Replay Buffer is On or Off", x: 530, y: 275, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  rect({ name: "S1A-Rec", x: 806, y: 266, width: 170, height: 34, parent: heroA, props: { fill: "#1A1212", cornerRadius: 6, stroke: C2.rec, strokeWeight: 1 } });
  text({ name: "S1A-RecT", characters: "Start Recording  Alt+R", x: 824, y: 275, parent: heroA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.recText } });

  // Audio Mixer Strip with clear On/Muted labels
  const mixA = bezelCard(mAfter, "S1A-Mix", 24, 514, 1028, 86);
  text({ name: "S1A-M1", characters: "Game Audio   [On · 100%]", x: 24, y: 16, parent: mixA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "S1A-M1B", x: 24, y: 46, width: 440, height: 6, parent: mixA, props: { fill: C2.accent, cornerRadius: 3 } });
  text({ name: "S1A-M2", characters: "Microphone   [Off · Click icon to enable]", x: 520, y: 16, parent: mixA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textMuted } });
  rect({ name: "S1A-M2B", x: 520, y: 46, width: 440, height: 6, parent: mixA, props: { fill: C2.divider, cornerRadius: 3 } });
}

// =========================================================================
// PAIR 2: PROFILES (Before vs After)
// =========================================================================
{
  const { main: mB } = buildClarityShell("02-Profiles-Before", 1360, 0, "Profiles", { after: false });
  text({ name: "P2B-Title", characters: "Capture Profiles", x: 24, y: 22, parent: mB, props: { fontFamily: "Playfair Display", fontSize: 36, fill: C2.text } });
  text({ name: "P2B-Sub", characters: "Bind rolling buffer window, FPS, bitrate, and codec per game executable.", x: 24, y: 66, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });

  const fgB = bezelCard(mB, "P2B-Fg", 24, 98, 1028, 76);
  text({ name: "P2B-FgT", characters: "ACTIVE FOREGROUND WINDOW:  cs2.exe  Counter-Strike 2", x: 20, y: 24, parent: fgB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "P2B-Map", x: 740, y: 14, width: 170, height: 34, parent: fgB, props: { fill: C2.accent, cornerRadius: 17 } });
  text({ name: "P2B-MapT", characters: "Map to Selected Profile", x: 758, y: 23, parent: fgB, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });
  rect({ name: "P2B-Prb", x: 920, y: 14, width: 80, height: 34, parent: fgB, props: { fill: C2.elevated, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "P2B-PrbT", characters: "Probe", x: 944, y: 23, parent: fgB, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });

  // Ambiguous Default card
  const cB = bezelCard(mB, "P2B-Card", 24, 198, 330, 140);
  text({ name: "P2B-CT", characters: "Default   [ACTIVE]", x: 18, y: 16, parent: cB, props: { fontFamily: "Inter", fontSize: 13, fill: C2.accent } });
  text({ name: "P2B-CS", characters: "60s / 60fps / 12 Mbps / H264", x: 18, y: 44, parent: cB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });
  text({ name: "P2B-CN", characters: "(Even when Settings are 30fps / 10 Mbps!)", x: 18, y: 74, parent: cB, props: { fontFamily: "Inter", fontSize: 11, fill: C2.warn } });

  rect({ name: "P2B-Audit", x: 24, y: 372, width: 1028, height: 140, parent: mB, props: { fill: C2.warnBg, cornerRadius: 12, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "P2B-AH", characters: "AUDIT FINDINGS ON PROFILES VIEW", x: 44, y: 390, parent: mB, props: { fontFamily: "Inter", fontSize: 11, fill: C2.warn, letterSpacing: 1.4 } });
  text({ name: "P2B-A1", characters: "1. Shows Default as ACTIVE even if Global Settings differ; never shows what FPS/bitrate is live now.", x: 44, y: 416, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "P2B-A2", characters: "2. Applying a profile that needs an engine restart shows no restart action here.", x: 44, y: 440, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "P2B-A3", characters: "3. 'Probe' is jargon; 'Map to Selected Profile' hides which profile; Delete has no confirmation.", x: 44, y: 464, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });

  // AFTER
  const { main: mA } = buildClarityShell("02-Profiles-After", 1360, 880, "Profiles", {
    after: true,
    configSource: "Profile: Cinema",
    liveSpec: "Live: 1080p · 60 fps · 12 Mbps",
    needsRestart: true,
  });
  text({ name: "P2A-Title", characters: "Capture Profiles", x: 24, y: 20, parent: mA, props: { fontFamily: "Playfair Display", fontSize: 36, fill: C2.text } });
  text({ name: "P2A-Sub", characters: "Save Replay Buffer length, FPS, bitrate, and codec presets for each game.", x: 24, y: 64, parent: mA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });

  // Tactile switch for Auto-switch
  rect({ name: "P2A-SwBox", x: 762, y: 24, width: 290, height: 42, parent: mA, props: { fill: C2.surface, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "P2A-SwLbl", characters: "Auto-switch on game focus", x: 778, y: 37, parent: mA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "P2A-SwPill", x: 992, y: 33, width: 48, height: 24, parent: mA, props: { fill: C2.okBg, cornerRadius: 12, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "P2A-SwOn", characters: "ON", x: 1007, y: 38, parent: mA, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok } });

  // Live vs Configured Source Banner
  const liveA = bezelCard(mA, "P2A-Live", 24, 96, 1028, 92, { outerStroke: C2.warn });
  text({ name: "P2A-LK", characters: "ACTIVE SOURCE: PROFILE (CINEMA)   ·   RESTART REQUIRED FOR BITRATE & CODEC", x: 20, y: 14, parent: liveA, props: { fontFamily: "Inter", fontSize: 10, fill: C2.warn, letterSpacing: 1.2 } });
  text({ name: "P2A-LV1", characters: "Live Engine Now: 120s Replay Buffer · 60 fps · 12 Mbps · H.264", x: 20, y: 36, parent: liveA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "P2A-LV2", characters: "Configured Target: 120s Replay Buffer · 60 fps · 25 Mbps · HEVC", x: 20, y: 56, parent: liveA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  rect({ name: "P2A-RstBtn", x: 856, y: 22, width: 140, height: 34, parent: liveA, props: { fill: C2.accent, cornerRadius: 17 } });
  text({ name: "P2A-RstTxt", characters: "Restart Engine", x: 882, y: 31, parent: liveA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });

  // Foreground detector with explicit target name & Detect Window
  const fgA = bezelCard(mA, "P2A-Fg", 24, 202, 1028, 72);
  text({ name: "P2A-FgT", characters: "FOCUSED WINDOW:  cs2.exe  Counter-Strike 2", x: 20, y: 22, parent: fgA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "P2A-Map", x: 690, y: 12, width: 184, height: 34, parent: fgA, props: { fill: C2.accent, cornerRadius: 17 } });
  text({ name: "P2A-MapT", characters: "Map to Competitive", x: 726, y: 21, parent: fgA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });
  rect({ name: "P2A-Det", x: 884, y: 12, width: 116, height: 34, parent: fgA, props: { fill: C2.elevated, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "P2A-DetT", characters: "Detect Window", x: 902, y: 21, parent: fgA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });

  // 3 Profile Cards showing Active vs Pending Restart + Inline Delete Confirmation
  const pCards = [
    { name: "Default", badge: null, spec: "60s · 60 fps · 12 Mbps · H.264", btn: "Apply", confirmDel: false },
    { name: "Competitive", badge: null, spec: "30s · 60 fps · 12 Mbps · H.264", btn: "Apply", confirmDel: true },
    { name: "Cinema", badge: "PENDING RESTART", spec: "120s · 60 fps · 25 Mbps · HEVC", btn: "Applied", confirmDel: false },
  ];
  pCards.forEach((pc, idx) => {
    const card = bezelCard(mA, `P2A-Card-${idx}`, 24 + idx * 348, 294, 332, 152, {
      innerStroke: pc.badge ? C2.warn : C2.divider,
    });
    text({ name: `P2A-CN-${idx}`, characters: pc.name, x: 18, y: 16, parent: card, props: { fontFamily: "Inter", fontSize: 14, fill: C2.text } });
    if (pc.badge) {
      rect({ name: `P2A-CB-${idx}`, x: 186, y: 13, width: 116, height: 22, parent: card, props: { fill: C2.warnBg, cornerRadius: 5, stroke: C2.warn, strokeWeight: 1 } });
      text({ name: `P2A-CBT-${idx}`, characters: pc.badge, x: 194, y: 17, parent: card, props: { fontFamily: "Inter", fontSize: 9, fill: C2.warn } });
    }
    text({ name: `P2A-CS-${idx}`, characters: pc.spec, x: 18, y: 48, parent: card, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });
    rect({ name: `P2A-B1-${idx}`, x: 18, y: 96, width: 82, height: 28, parent: card, props: { fill: pc.badge ? C2.elevated : C2.accent, cornerRadius: 14 } });
    text({ name: `P2A-B1T-${idx}`, characters: pc.btn, x: 40, y: 103, parent: card, props: { fontFamily: "Inter", fontSize: 11, fill: pc.badge ? C2.textMuted : C2.bg } });
    if (pc.confirmDel) {
      rect({ name: `P2A-DelC-${idx}`, x: 164, y: 96, width: 78, height: 28, parent: card, props: { fill: C2.rec, cornerRadius: 6 } });
      text({ name: `P2A-DelCT-${idx}`, characters: "Confirm", x: 180, y: 103, parent: card, props: { fontFamily: "Inter", fontSize: 11, fill: C2.white } });
      rect({ name: `P2A-DelX-${idx}`, x: 248, y: 96, width: 54, height: 28, parent: card, props: { fill: C2.elevated, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
      text({ name: `P2A-DelXT-${idx}`, characters: "Cancel", x: 258, y: 103, parent: card, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
    }
  });
}

// =========================================================================
// PAIR 3: SETTINGS (Before vs After)
// =========================================================================
{
  const { main: mB } = buildClarityShell("03-Settings-Before", 2720, 0, "Settings", { after: false });
  text({ name: "S3B-Title", characters: "Settings", x: 24, y: 20, parent: mB, props: { fontFamily: "Playfair Display", fontSize: 36, fill: C2.text } });
  text({ name: "S3B-Sub", characters: "Hotkeys, GPU video pipeline, audio routing, storage safety, and power policy.", x: 24, y: 64, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });

  // False Restart Banner bug
  rect({ name: "S3B-Bug", x: 24, y: 94, width: 1028, height: 44, parent: mB, props: { fill: C2.warnBg, cornerRadius: 10, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "S3B-BugT", characters: "Restart Engine Required (BUG: 'H.264' !== 'h264' triggered this even when nothing changed!)", x: 40, y: 109, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.warn } });

  // Old vague controls
  const pB = bezelCard(mB, "S3B-Modes", 24, 152, 1028, 250);
  const oldRows = [
    ["Arm / Disarm Buffer", "Release or allocate rolling ring"],
    ["Game Performance Mode", "Caps capture at 1080p 60fps so ultrawide displays do not contend with games."],
    ["Open Trimmer After Save", "Opens modal trimmer after UI or desktop save (never steals game focus)."],
    ["Privacy Gate When Desktop Focused", "Clears ring buffer and pauses replay capture while KAGE or Windows desktop owns focus."],
    ["Adaptive ECO Capture", "Shrinks replay buffer automatically when laptop battery or free system RAM drops."],
  ];
  oldRows.forEach(([l, h], idx) => {
    const ry = 18 + idx * 44;
    text({ name: `S3B-RL-${idx}`, characters: l, x: 20, y: ry, parent: pB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
    text({ name: `S3B-RH-${idx}`, characters: h, x: 20, y: ry + 16, parent: pB, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
    rect({ name: `S3B-Chk-${idx}`, x: 970, y: ry + 6, width: 16, height: 16, parent: pB, props: { fill: C2.accent, cornerRadius: 3 } });
  });

  rect({ name: "S3B-Audit", x: 24, y: 420, width: 1028, height: 160, parent: mB, props: { fill: C2.warnBg, cornerRadius: 12, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "S3B-AH", characters: "AUDIT FINDINGS ON SETTINGS VIEW", x: 44, y: 438, parent: mB, props: { fontFamily: "Inter", fontSize: 11, fill: C2.warn, letterSpacing: 1.4 } });
  text({ name: "S3B-A1", characters: "1. Tiny bare checkboxes make On/Off state hard to scan; Game Mode / ECO / Privacy overlap.", x: 44, y: 464, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "S3B-A2", characters: "2. 'Open Trimmer After Save' label hides desktop-only behavior; 'Run Cleanup Now' silently disabled.", x: 44, y: 488, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "S3B-A3", characters: "3. Hotkey conflicts don't name which action collided; bare key presses fail silently.", x: 44, y: 512, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "S3B-A4", characters: "4. Codec string comparison bug ('H.264' vs 'h264') caused false Restart Engine banners.", x: 44, y: 536, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });

  // AFTER
  const { main: mA } = buildClarityShell("03-Settings-After", 2720, 880, "Settings", {
    after: true,
    configSource: "Custom Settings",
    liveSpec: "Live: 1080p · 60 fps · 12 Mbps",
    needsRestart: false,
  });
  text({ name: "S3A-Title", characters: "Settings", x: 24, y: 20, parent: mA, props: { fontFamily: "Playfair Display", fontSize: 36, fill: C2.text } });
  rect({ name: "S3A-Src", x: 174, y: 26, width: 224, height: 24, parent: mA, props: { fill: C2.accentBg, cornerRadius: 6, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "S3A-SrcT", characters: "Active Config: Custom Settings", x: 188, y: 31, parent: mA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  text({ name: "S3A-Sub", characters: "Live now: 60s Replay Buffer · 60 fps · 12 Mbps · H.264. Editing capture sliders switches from a profile to Custom Settings.", x: 24, y: 64, parent: mA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });

  // Hotkeys card with clear labels + conflict note
  const hkA = bezelCard(mA, "S3A-HK", 24, 94, 1028, 152);
  text({ name: "S3A-HKH", characters: "Global Shortcuts", x: 20, y: 14, parent: hkA, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  rect({ name: "S3A-HKR", x: 874, y: 14, width: 122, height: 26, parent: hkA, props: { fill: C2.elevated, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "S3A-HKRT", characters: "Reset Defaults", x: 894, y: 20, parent: hkA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  const hkItems = [
    ["Save Instant Replay", "Save the last 60s as an MP4 clip", "Alt+C"],
    ["Start / Stop Recording", "Record continuously straight to MP4", "Alt+R"],
    ["Turn Replay Buffer On / Off", "Start or stop background replay memory", "Alt+Shift+C"],
  ];
  hkItems.forEach(([t, d, k], idx) => {
    const hx = 20 + idx * 332;
    rect({ name: `S3A-H-${idx}`, x: hx, y: 52, width: 316, height: 74, parent: hkA, props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 } });
    text({ name: `S3A-HT-${idx}`, characters: t, x: hx + 12, y: 62, parent: hkA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
    text({ name: `S3A-HD-${idx}`, characters: d, x: hx + 12, y: 80, parent: hkA, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
    rect({ name: `S3A-HB-${idx}`, x: hx + 12, y: 98, width: 292, height: 22, parent: hkA, props: { fill: C2.elevated, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
    text({ name: `S3A-HK-${idx}`, characters: k, x: hx + 132, y: 102, parent: hkA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  });

  // Modes & Behavior card with explicit On/Off pill switches and 1-sentence descriptions
  const modesA = bezelCard(mA, "S3A-Modes", 24, 260, 1028, 326);
  text({ name: "S3A-MH", characters: "Performance, Privacy & Trimmer Behavior", x: 20, y: 14, parent: modesA, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  const newRows = [
    ["Game Mode", "Caps capture to 1080p 60 fps (or 720p 30 fps / 6 Mbps on integrated GPUs) while running, reducing FPS impact in games.", true],
    ["Open Trimmer After Save (Desktop / KAGE Focus Only)", "Opens the trimmer when you save from KAGE or on the desktop. Never steals focus while a game is active.", true],
    ["Privacy Pause", "Pauses and clears the Replay Buffer after 10s whenever Windows Desktop or KAGE is focused; resumes in-game.", false],
    ["Adaptive ECO", "Shortens the Replay Buffer to 30s (and 30 fps on next start) automatically when battery or free RAM drops below limit.", false],
  ];
  newRows.forEach(([l, h, on], idx) => {
    const ry = 56 + idx * 62;
    text({ name: `S3A-RL-${idx}`, characters: l, x: 20, y: ry, parent: modesA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
    text({ name: `S3A-RH-${idx}`, characters: h, x: 20, y: ry + 18, width: 880, parent: modesA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
    rect({
      name: `S3A-Sw-${idx}`,
      x: 924,
      y: ry + 6,
      width: 68,
      height: 26,
      parent: modesA,
      props: { fill: on ? C2.okBg : C2.sidebar, cornerRadius: 13, stroke: on ? C2.ok : C2.borderControl, strokeWeight: 1 },
    });
    text({
      name: `S3A-SwT-${idx}`,
      characters: on ? "ON" : "OFF",
      x: on ? 948 : 945,
      y: ry + 12,
      parent: modesA,
      props: { fontFamily: "Inter", fontSize: 10, fill: on ? C2.ok : C2.textMuted },
    });
  });
}

// =========================================================================
// PAIR 4: LIBRARY & TRIMMER (Before vs After)
// =========================================================================
{
  const { main: mB } = buildClarityShell("04-Library-Trimmer-Before", 4080, 0, "Library", { after: false });
  text({ name: "L4B-Title", characters: "Clip Library & Trimmer", x: 24, y: 20, parent: mB, props: { fontFamily: "Playfair Display", fontSize: 36, fill: C2.text } });
  const cB = bezelCard(mB, "L4B-Card", 24, 80, 480, 260);
  rect({ name: "L4B-Th", x: 16, y: 16, width: 436, height: 156, parent: cB, props: { fill: C2.bg, cornerRadius: 8 } });
  rect({ name: "L4B-Del", x: 416, y: 24, width: 28, height: 28, parent: cB, props: { fill: C2.recBg, cornerRadius: 6, stroke: C2.rec, strokeWeight: 1 } });
  text({ name: "L4B-DelT", characters: "X", x: 426, y: 31, parent: cB, props: { fontFamily: "Inter", fontSize: 11, fill: C2.recText } });
  text({ name: "L4B-Warn", characters: "Single-click Trash immediately deletes MP4 with zero confirmation!", x: 16, y: 192, parent: cB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.warn } });
  text({ name: "L4B-Warn2", characters: "Trimmer 'Keep original' unchecked silently overwrites original file.", x: 16, y: 214, parent: cB, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  const { main: mA } = buildClarityShell("04-Library-Trimmer-After", 4080, 880, "Library", { after: true });
  text({ name: "L4A-Title", characters: "Clip Library & Trimmer", x: 24, y: 20, parent: mA, props: { fontFamily: "Playfair Display", fontSize: 36, fill: C2.text } });
  const cA = bezelCard(mA, "L4A-Card", 24, 80, 480, 260);
  rect({ name: "L4A-Th", x: 16, y: 16, width: 436, height: 156, parent: cA, props: { fill: C2.bg, cornerRadius: 8 } });
  rect({ name: "L4A-Conf", x: 300, y: 24, width: 82, height: 28, parent: cA, props: { fill: C2.rec, cornerRadius: 6 } });
  text({ name: "L4A-ConfT", characters: "Confirm Del", x: 309, y: 31, parent: cA, props: { fontFamily: "Inter", fontSize: 10, fill: C2.white } });
  rect({ name: "L4A-Canc", x: 388, y: 24, width: 56, height: 28, parent: cA, props: { fill: C2.elevated, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "L4A-CancT", characters: "Cancel", x: 398, y: 31, parent: cA, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  text({ name: "L4A-Ok", characters: "Two-step inline delete confirmation on clip cards + batch delete.", x: 16, y: 192, parent: cA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.ok } });
  text({ name: "L4A-Ok2", characters: "Trimmer clearly labels 'Save Trim (Replaces Original)' vs 'Save Trimmed Copy'.", x: 16, y: 214, parent: cA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  const tA = bezelCard(mA, "L4A-TrimBar", 24, 360, 1028, 130);
  text({ name: "L4A-TH", characters: "Trimmer Action Bar Clarity", x: 20, y: 16, parent: tA, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "L4A-TD", characters: "Tooltips on Star, Close, Add Tag, Split at Playhead. Cancel button beside Confirm Delete. Explicit overwrite warning.", x: 20, y: 50, parent: tA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });
  rect({ name: "L4A-BtnS", x: 746, y: 74, width: 246, height: 34, parent: tA, props: { fill: C2.accent, cornerRadius: 17 } });
  text({ name: "L4A-BtnST", characters: "Save Trim (Replaces Original)", x: 778, y: 83, parent: tA, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });
}

// =========================================================================
// PAIR 5: TELEMETRY (Before vs After)
// =========================================================================
{
  const { main: mB } = buildClarityShell("05-Telemetry-Before", 5440, 0, "Telemetry", { after: false });
  text({ name: "T5B-Title", characters: "Signal Flow Telemetry", x: 24, y: 20, parent: mB, props: { fontFamily: "Playfair Display", fontSize: 36, fill: C2.text } });
  text({ name: "T5B-Sub", characters: "Three-stage hardware capture inspection from DXGI duplication to AAC/MP4 output.", x: 24, y: 64, parent: mB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });
  const cB = bezelCard(mB, "T5B-Note", 24, 104, 1028, 120);
  text({ name: "T5B-NT", characters: "Technical metrics stay here, but Stage 03 said 'Game Performance' instead of 'Game Mode', and active config source was missing.", x: 20, y: 42, parent: cB, props: { fontFamily: "Inter", fontSize: 12, fill: C2.warn } });

  const { main: mA } = buildClarityShell("05-Telemetry-After", 5440, 880, "Telemetry", { after: true });
  text({ name: "T5A-Title", characters: "Signal Flow Telemetry", x: 24, y: 20, parent: mA, props: { fontFamily: "Playfair Display", fontSize: 36, fill: C2.text } });
  text({ name: "T5A-Sub", characters: "Technical pipeline diagnostics: DXGI Desktop Duplication, GPU encoder timings, ring buffer packets, and QPC audio sync.", x: 24, y: 64, parent: mA, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });
  const s1 = bezelCard(mA, "T5A-S1", 24, 104, 330, 260);
  text({ name: "T5A-S1H", characters: "STAGE 01 / CAPTURE", x: 18, y: 16, parent: s1, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent, letterSpacing: 1.5 } });
  text({ name: "T5A-S1T", characters: "DXGI Desktop Duplication", x: 18, y: 40, parent: s1, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "T5A-S1V", characters: "60.0 fps · 1920x1080", x: 18, y: 80, parent: s1, props: { fontFamily: "Inter", fontSize: 14, fill: C2.text } });
  const s2 = bezelCard(mA, "T5A-S2", 372, 104, 330, 260);
  text({ name: "T5A-S2H", characters: "STAGE 02 / ENCODER", x: 18, y: 16, parent: s2, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent, letterSpacing: 1.5 } });
  text({ name: "T5A-S2T", characters: "NV12 Transform & MP4 Sink", x: 18, y: 40, parent: s2, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "T5A-S2V", characters: "1.24 ms avg · NVENC H.264", x: 18, y: 80, parent: s2, props: { fontFamily: "Inter", fontSize: 14, fill: C2.text } });
  const s3 = bezelCard(mA, "T5A-S3", 720, 104, 332, 260);
  text({ name: "T5A-S3H", characters: "STAGE 03 / AUDIO & SYNC", x: 18, y: 16, parent: s3, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent, letterSpacing: 1.5 } });
  text({ name: "T5A-S3T", characters: "QPC Clock Alignment", x: 18, y: 40, parent: s3, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "T5A-S3V", characters: "+0.8 ms · Game Mode ON", x: 18, y: 80, parent: s3, props: { fontFamily: "Inter", fontSize: 14, fill: C2.ok } });
}

// =========================================================================
// PAGE 4: Voice AI Denoise v2.3
// =========================================================================
const voicePage = addPage("Voice AI Denoise v2.3", "#050504");

function buildV23Shell(frameName, xOffset, activeNav, opts = {}) {
  const root = createFrame({
    name: frameName,
    x: xOffset,
    y: 0,
    width: 1280,
    height: 820,
    parent: voicePage,
    props: { fill: C2.bg, clip: true },
  });

  // 38px TitleBar
  const titlebar = createFrame({
    name: `${frameName}-TitleBar`,
    x: 0,
    y: 0,
    width: 1280,
    height: 38,
    parent: root,
    props: { fill: C2.sidebar },
  });
  rect({ name: `${frameName}-TbDiv`, x: 0, y: 37, width: 1280, height: 1, parent: titlebar, props: { fill: C2.divider } });
  text({ name: `${frameName}-TbBrand`, characters: "KAGE STUDIO", x: 16, y: 12, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary, letterSpacing: 2 } });

  rect({
    name: `${frameName}-TbPill`,
    x: 124,
    y: 7,
    width: 128,
    height: 24,
    parent: titlebar,
    props: { fill: C2.okBg, cornerRadius: 6, stroke: C2.ok, strokeWeight: 1 },
  });
  circle({ name: `${frameName}-TbDot`, x: 134, y: 16, size: 6, parent: titlebar, props: { fill: C2.ok } });
  text({ name: `${frameName}-TbPillTxt`, characters: "Replay On · 58s", x: 146, y: 12, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.ok } });

  text({
    name: `${frameName}-TbSpec`,
    characters: "1920x1080 · 60 fps · 12 Mbps · Mic AI Denoise",
    x: 266,
    y: 12,
    parent: titlebar,
    props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted },
  });

  rect({
    name: `${frameName}-TagBadge`,
    x: 818,
    y: 7,
    width: 196,
    height: 24,
    parent: titlebar,
    props: { fill: C2.accentBg, cornerRadius: 6, stroke: C2.accent, strokeWeight: 1 },
  });
  text({
    name: `${frameName}-TagTxt`,
    characters: opts.tagLabel ?? "VOICE AI DENOISE v2.3",
    x: 834,
    y: 12,
    parent: titlebar,
    props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent, letterSpacing: 1 },
  });

  rect({ name: `${frameName}-TbFolder`, x: 1030, y: 6, width: 100, height: 26, parent: titlebar, props: { fill: C2.surface, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${frameName}-TbFolderTxt`, characters: "Clips Folder", x: 1048, y: 12, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  text({ name: `${frameName}-TbWin`, characters: "_    []    x", x: 1188, y: 11, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  // 204px Sidebar
  const sidebar = createFrame({
    name: `${frameName}-Sidebar`,
    x: 0,
    y: 38,
    width: 204,
    height: 714,
    parent: root,
    props: { fill: C2.sidebar },
  });
  rect({ name: `${frameName}-SbDiv`, x: 203, y: 0, width: 1, height: 714, parent: sidebar, props: { fill: C2.divider } });
  rect({ name: `${frameName}-SbLogo`, x: 14, y: 16, width: 32, height: 32, parent: sidebar, props: { fill: C2.surface, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: `${frameName}-SbLogoK`, characters: "K", x: 25, y: 22, parent: sidebar, props: { fontFamily: "Playfair Display", fontSize: 18, fill: C2.accent } });
  text({ name: `${frameName}-SbName`, characters: "KAGE", x: 56, y: 14, parent: sidebar, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: `${frameName}-SbSub`, characters: "INSTANT REPLAY", x: 56, y: 38, parent: sidebar, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1.4 } });

  const navs = ["Studio", "Library", "Profiles", "Telemetry", "Settings"];
  navs.forEach((label, idx) => {
    const ny = 72 + idx * 40;
    const active = label === activeNav;
    if (active) {
      rect({
        name: `${frameName}-NavAct-${label}`,
        x: 12,
        y: ny,
        width: 180,
        height: 34,
        parent: sidebar,
        props: { fill: C2.elevated, cornerRadius: 10, stroke: C2.borderControl, strokeWeight: 1 },
      });
    }
    text({
      name: `${frameName}-NavLbl-${label}`,
      characters: label,
      x: 28,
      y: ny + 9,
      parent: sidebar,
      props: { fontFamily: "Inter", fontSize: 13, fill: active ? C2.text : C2.textSecondary },
    });
  });

  // Active Config Card
  const cfgCard = createFrame({
    name: `${frameName}-SbCfg`,
    x: 12,
    y: 292,
    width: 180,
    height: 86,
    parent: sidebar,
    props: { fill: C2.surface, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: `${frameName}-SbCfgK`, characters: "ACTIVE CONFIG", x: 12, y: 10, parent: cfgCard, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1.2 } });
  text({ name: `${frameName}-SbCfgV`, characters: "Profile: Default", x: 12, y: 25, parent: cfgCard, props: { fontFamily: "Inter", fontSize: 12, fill: C2.accent } });
  text({ name: `${frameName}-SbCfgLive`, characters: "Live: 1080p · 60 fps · 12 Mbps", x: 12, y: 44, parent: cfgCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  text({ name: `${frameName}-SbCfgOk`, characters: "AI Denoise · Krisp Studio", x: 12, y: 62, parent: cfgCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok } });

  // Bottom Hardware Card
  const hw = createFrame({
    name: `${frameName}-SbHw`,
    x: 12,
    y: 590,
    width: 180,
    height: 112,
    parent: sidebar,
    props: { fill: C2.surface, cornerRadius: 12, stroke: C2.divider, strokeWeight: 1 },
  });
  [
    ["Encoder", "NVIDIA NVENC", C2.text],
    ["Buffer RAM", "88.2 MB", C2.textSecondary],
    ["Mic DSP", "RNNoise ~0.1%", C2.ok],
    ["Disk Free", "184.0 GB", C2.text],
  ].forEach(([k, v, col], idx) => {
    const ry = 12 + idx * 23;
    text({ name: `${frameName}-HwK-${idx}`, characters: k, x: 12, y: ry, parent: hw, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
    text({ name: `${frameName}-HwV-${idx}`, characters: v, x: 88, y: ry, parent: hw, props: { fontFamily: "Inter", fontSize: 11, fill: col } });
  });

  // 68px Bottom TransportBar
  const tb = createFrame({
    name: `${frameName}-TransportBar`,
    x: 0,
    y: 752,
    width: 1280,
    height: 68,
    parent: root,
    props: { fill: C2.sidebar },
  });
  rect({ name: `${frameName}-TrDiv`, x: 0, y: 0, width: 1280, height: 1, parent: tb, props: { fill: C2.divider } });
  circle({ name: `${frameName}-TrDot`, x: 18, y: 21, size: 8, parent: tb, props: { fill: C2.ok } });
  text({ name: `${frameName}-TrMain`, characters: "Replay Buffer On · 58s / 60s (97%)", x: 34, y: 17, parent: tb, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: `${frameName}-TrSub`, characters: "60 fps · 12 Mbps · Mic AI Denoise On (Krisp Studio)", x: 34, y: 38, parent: tb, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });

  rect({ name: `${frameName}-TrSave`, x: 800, y: 16, width: 162, height: 36, parent: tb, props: { fill: C2.accent, cornerRadius: 18 } });
  text({ name: `${frameName}-TrSaveTxt`, characters: "Save Replay  Alt+C", x: 820, y: 26, parent: tb, props: { fontFamily: "Inter", fontSize: 12, fill: C2.bg } });
  rect({ name: `${frameName}-TrRec`, x: 974, y: 16, width: 116, height: 36, parent: tb, props: { fill: "#1A1212", cornerRadius: 6, stroke: C2.rec, strokeWeight: 1 } });
  text({ name: `${frameName}-TrRecTxt`, characters: "REC  Alt+R", x: 996, y: 26, parent: tb, props: { fontFamily: "Inter", fontSize: 12, fill: C2.recText } });
  rect({ name: `${frameName}-TrTog`, x: 1102, y: 16, width: 162, height: 36, parent: tb, props: { fill: C2.surface, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${frameName}-TrTogTxt`, characters: "Buffer Off  Alt+Shift+C", x: 1116, y: 26, parent: tb, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });

  const main = createFrame({
    name: `${frameName}-Main`,
    x: 204,
    y: 38,
    width: 1076,
    height: 714,
    parent: root,
    props: { fill: C2.bg, clip: true },
  });

  return { root, main };
}

function togglePill(parent, name, x, y, on) {
  rect({
    name: `${name}-Bg`,
    x,
    y,
    width: 68,
    height: 26,
    parent,
    props: {
      fill: on ? C2.okBg : C2.sidebar,
      cornerRadius: 13,
      stroke: on ? C2.ok : C2.borderControl,
      strokeWeight: 1,
    },
  });
  if (on) {
    text({ name: `${name}-Txt`, characters: "ON", x: x + 12, y: y + 6, parent, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok } });
    circle({ name: `${name}-Knob`, x: x + 46, y: y + 5, size: 16, parent, props: { fill: C2.ok } });
  } else {
    circle({ name: `${name}-Knob`, x: x + 6, y: y + 5, size: 16, parent, props: { fill: C2.borderControl } });
    text({ name: `${name}-Txt`, characters: "OFF", x: x + 34, y: y + 6, parent, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  }
}

function sliderBar(parent, name, x, y, width, pct) {
  rect({ name: `${name}-Track`, x, y: y + 5, width, height: 6, parent, props: { fill: C2.divider, cornerRadius: 3, stroke: C2.borderControl, strokeWeight: 1 } });
  const fillW = Math.max(8, Math.round((width * pct) / 100));
  rect({ name: `${name}-Fill`, x, y: y + 5, width: fillW, height: 6, parent, props: { fill: C2.accent, cornerRadius: 3 } });
  circle({ name: `${name}-Thumb`, x: x + fillW - 8, y, size: 16, parent, props: { fill: C2.accent, stroke: C2.bg, strokeWeight: 2 } });
}

// =========================================================================
// FRAME 1: 01-Settings-Voice-AI-Krisp (1280x820)
// =========================================================================
{
  const { main } = buildV23Shell("01-Settings-Voice-AI-Krisp", 0, "Settings", {
    tagLabel: "VOICE AI DENOISE v2.3",
  });

  text({ name: "V1-Title", characters: "Settings", x: 24, y: 18, parent: main, props: { fontFamily: "Playfair Display", fontSize: 34, fill: C2.text } });
  rect({ name: "V1-CfgBadge", x: 166, y: 24, width: 214, height: 24, parent: main, props: { fill: C2.accentBg, cornerRadius: 6, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "V1-CfgBadgeT", characters: "Active Config: Profile: Default", x: 178, y: 29, parent: main, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  text({ name: "V1-Sub", characters: "Audio Routing & Voice Processing — Krisp-style neural RNNoise + Discord-style voice sensitivity gate.", x: 24, y: 58, parent: main, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });

  // Left Bezel Card: Audio & Voice Processing (650px wide)
  const audioCard = bezelCard(main, "V1-AudioCard", 24, 86, 650, 608);
  text({ name: "V1-AudioH", characters: "Audio Routing & Voice Processing", x: 20, y: 12, parent: audioCard, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });

  // Mic capture toggle + device selector
  text({ name: "V1-MicLbl", characters: "Capture Microphone", x: 20, y: 42, parent: audioCard, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "V1-MicHint", characters: "Records your selected microphone alongside game audio.", x: 20, y: 58, parent: audioCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  togglePill(audioCard, "V1-MicSw", 550, 44, true);

  rect({ name: "V1-MicDev", x: 20, y: 78, width: 598, height: 30, parent: audioCard, props: { fill: C2.bg, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "V1-MicDevT", characters: "Shure MV7 USB Microphone (Default)", x: 32, y: 86, parent: audioCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "V1-MicDevA", characters: "v", x: 598, y: 86, parent: audioCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });

  // Recessed Obsidian Voice AI Sub-panel
  const aiPanel = createFrame({
    name: "V1-VoiceAIPanel",
    x: 20,
    y: 116,
    width: 598,
    height: 472,
    parent: audioCard,
    props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 },
  });

  // Header row: AI Noise Suppression + LIVE pill + Toggle ON
  text({ name: "V1-AIHead", characters: "AI Noise Suppression (Krisp-style Neural RNNoise)", x: 16, y: 12, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 13, fill: C2.text } });
  rect({ name: "V1-LivePill", x: 16, y: 32, width: 174, height: 18, parent: aiPanel, props: { fill: C2.accentBg, cornerRadius: 5, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "V1-LivePillT", characters: "LIVE · ~0.1% CPU · OFFLINE", x: 24, y: 35, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 9, fill: C2.accent, letterSpacing: 0.8 } });
  rect({ name: "V1-TestBadge", x: 198, y: 32, width: 92, height: 18, parent: aiPanel, props: { fill: C2.okBg, cornerRadius: 5, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "V1-TestBadgeT", characters: "TESTING LIVE", x: 208, y: 35, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 9, fill: C2.ok, letterSpacing: 0.7 } });
  togglePill(aiPanel, "V1-AISw", 514, 14, true);
  text({
    name: "V1-AIDesc",
    characters: "Neural RNNoise speech model removes keyboard clacks, mouse clicks, fan hum, and room noise offline.",
    x: 16,
    y: 55,
    width: 566,
    parent: aiPanel,
    props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted },
  });

  // Quick Presets segmented bar
  text({ name: "V1-PreLbl", characters: "VOICE PRESET", x: 16, y: 74, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1.2 } });
  const preBar = createFrame({
    name: "V1-PreBar",
    x: 16,
    y: 88,
    width: 566,
    height: 30,
    parent: aiPanel,
    props: { fill: C2.bg, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 },
  });
  const presets = [
    { label: "Natural", active: false, x: 4, w: 136 },
    { label: "Krisp Studio", active: true, x: 144, w: 140 },
    { label: "Esports Max", active: false, x: 288, w: 140 },
    { label: "Custom", active: false, x: 432, w: 130, muted: true },
  ];
  presets.forEach((p, idx) => {
    if (p.active) {
      rect({ name: `V1-PreAct-${idx}`, x: p.x, y: 3, width: p.w, height: 24, parent: preBar, props: { fill: C2.accent, cornerRadius: 5 } });
    }
    text({
      name: `V1-PreT-${idx}`,
      characters: p.label,
      x: p.x + Math.round((p.w - p.label.length * 6.5) / 2),
      y: 8,
      parent: preBar,
      props: { fontFamily: "Inter", fontSize: 11, fill: p.active ? C2.bg : p.muted ? C2.textMuted : C2.textSecondary },
    });
  });

  // Live Mic Loopback & A/B Test Bar + Discord-Style Dual Input/Output Meter
  const meterBox = createFrame({
    name: "V1-MeterBox",
    x: 16,
    y: 126,
    width: 566,
    height: 142,
    parent: aiPanel,
    props: { fill: C2.bg, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });

  // Top Control Row: Active Loopback Toggle + A/B Mode Switcher
  rect({ name: "V1-LoopBtn", x: 12, y: 10, width: 158, height: 28, parent: meterBox, props: { fill: C2.okBg, cornerRadius: 7, stroke: C2.ok, strokeWeight: 1 } });
  circle({ name: "V1-LoopDot", x: 24, y: 20, size: 8, parent: meterBox, props: { fill: C2.ok } });
  text({ name: "V1-LoopTxt", characters: "Testing Live · Stop", x: 38, y: 17, parent: meterBox, props: { fontFamily: "Inter", fontSize: 11, fill: C2.ok } });

  const abSwitch = createFrame({
    name: "V1-ABSwitch",
    x: 244,
    y: 10,
    width: 310,
    height: 28,
    parent: meterBox,
    props: { fill: C2.surface, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 },
  });
  rect({ name: "V1-ABAfterBg", x: 3, y: 3, width: 158, height: 22, parent: abSwitch, props: { fill: C2.accent, cornerRadius: 5 } });
  text({ name: "V1-ABAfterT", characters: "After · AI Denoised", x: 24, y: 7, parent: abSwitch, props: { fontFamily: "Inter", fontSize: 10, fill: C2.bg } });
  text({ name: "V1-ABBeforeT", characters: "Before · Raw Mic", x: 186, y: 7, parent: abSwitch, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });

  rect({ name: "V1-LoopDiv", x: 12, y: 45, width: 542, height: 1, parent: meterBox, props: { fill: "#1E1A18" } });

  // Meter Readout Header: Dual Input -> Output dB readout
  text({ name: "V1-MeterTitle", characters: "LIVE INPUT LEVEL", x: 12, y: 54, parent: meterBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1.1 } });
  rect({ name: "V1-VoiceBadge", x: 126, y: 51, width: 96, height: 17, parent: meterBox, props: { fill: C2.okBg, cornerRadius: 4, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "V1-VoiceBadgeT", characters: "VOICE ACTIVE", x: 136, y: 54, parent: meterBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.ok } });
  text({ name: "V1-VadReadout", characters: "Input -21 dB -> Output -21 dB (Clean)", x: 354, y: 54, parent: meterBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });

  // Dual-Layer Meter Bar (-70 dB to 0 dB) with raw bronze floor + green clean output + threshold tick
  rect({ name: "V1-MeterBg", x: 12, y: 74, width: 542, height: 14, parent: meterBox, props: { fill: C2.elevated, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: "V1-MeterFloor", x: 12, y: 74, width: 194, height: 14, parent: meterBox, props: { fill: "#6B5744", cornerRadius: 7 } });
  rect({ name: "V1-MeterFill", x: 194, y: 74, width: 192, height: 14, parent: meterBox, props: { fill: C2.ok, cornerRadius: 4 } });
  rect({ name: "V1-MeterThreshTick", x: 205, y: 69, width: 3, height: 24, parent: meterBox, props: { fill: C2.accent, cornerRadius: 1 } });

  text({ name: "V1-DbMin", characters: "-70 dB", x: 12, y: 94, parent: meterBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  text({ name: "V1-DbThresh", characters: "VAD 94% · NOISE GATED (-75 dB) between phrases", x: 150, y: 94, parent: meterBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  text({ name: "V1-DbMax", characters: "0 dB", x: 528, y: 94, parent: meterBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });

  // Safety hint strip
  rect({ name: "V1-SafeStrip", x: 12, y: 113, width: 542, height: 21, parent: meterBox, props: { fill: C2.surface, cornerRadius: 5, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "V1-SafeTxt", characters: "Use headphones to prevent speaker echo · Auto-stops in 60s or on close", x: 22, y: 118, parent: meterBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted } });

  // Suppression Strength Slider (90%)
  text({ name: "V1-StrLbl", characters: "Suppression Strength", x: 16, y: 277, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "V1-StrVal", characters: "90%", x: 554, y: 277, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  sliderBar(aiPanel, "V1-StrSlider", 16, 295, 566, 90);

  // Auto Input Sensitivity (Neural VAD) toggle + AI Voice Sensitivity (55%)
  rect({ name: "V1-Div1", x: 16, y: 319, width: 566, height: 1, parent: aiPanel, props: { fill: C2.divider } });
  text({ name: "V1-AutoLbl", characters: "Auto Input Sensitivity (Neural VAD)", x: 16, y: 327, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "V1-AutoHint", characters: "Uses speech probability instead of fixed volume; switch off for manual -45 dB threshold.", x: 16, y: 343, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  togglePill(aiPanel, "V1-AutoSw", 514, 328, true);

  text({ name: "V1-SensLbl", characters: "AI Voice Sensitivity (0% Lenient – 100% Strict)", x: 16, y: 365, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "V1-SensVal", characters: "55% · Manual fallback -45 dB", x: 422, y: 365, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  sliderBar(aiPanel, "V1-SensSlider", 16, 383, 566, 55);

  // Bottom Row: Voice Hold Time (120 ms) + 80 Hz Low-Cut Rumble Filter
  rect({ name: "V1-Div2", x: 16, y: 409, width: 566, height: 1, parent: aiPanel, props: { fill: C2.divider } });
  text({ name: "V1-HoldLbl", characters: "Voice Hold Time", x: 16, y: 419, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "V1-HoldVal", characters: "120 ms", x: 244, y: 419, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  sliderBar(aiPanel, "V1-HoldSlider", 16, 438, 272, 28);

  text({ name: "V1-HpLbl", characters: "80 Hz Low-Cut Rumble Filter", x: 312, y: 419, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "V1-HpHint", characters: "Cuts desk thumps & fan hum", x: 312, y: 436, parent: aiPanel, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  togglePill(aiPanel, "V1-HpSw", 514, 422, true);

  // Right Bezel Card: Preset Reference & Manual Threshold Comparison
  const refCard = bezelCard(main, "V1-RefCard", 690, 86, 362, 608);
  text({ name: "V1-RefH", characters: "Voice Profiles & Spec", x: 20, y: 14, parent: refCard, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "V1-RefSub", characters: "All 8 microphone DSP controls apply live with zero engine restart.", x: 20, y: 46, width: 310, parent: refCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  const presetSpecs = [
    { name: "Natural", meta: "Strength 65% · Sens 35% · Hold 160 ms", desc: "Light room cleanup, preserves full vocal timbre.", active: false },
    { name: "Krisp Studio (Default)", meta: "Strength 90% · Sens 55% · Hold 120 ms", desc: "Balanced neural suppression for desk mics & headsets.", active: true },
    { name: "Esports Max", meta: "Strength 100% · Sens 78% · Hold 90 ms", desc: "Strict rejection for loud mechanical keyboards & clicks.", active: false },
  ];
  presetSpecs.forEach((ps, idx) => {
    const py = 84 + idx * 92;
    rect({
      name: `V1-PS-${idx}`,
      x: 20,
      y: py,
      width: 310,
      height: 80,
      parent: refCard,
      props: {
        fill: ps.active ? C2.accentBg : C2.sidebar,
        cornerRadius: 10,
        stroke: ps.active ? C2.accent : C2.divider,
        strokeWeight: 1,
      },
    });
    text({ name: `V1-PSN-${idx}`, characters: ps.name, x: 34, y: py + 12, parent: refCard, props: { fontFamily: "Inter", fontSize: 12, fill: ps.active ? C2.accent : C2.text } });
    text({ name: `V1-PSM-${idx}`, characters: ps.meta, x: 34, y: py + 32, parent: refCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
    text({ name: `V1-PSD-${idx}`, characters: ps.desc, x: 34, y: py + 50, width: 282, parent: refCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  });

  // Manual Threshold Mode Preview Card
  const manBox = createFrame({
    name: "V1-ManualBox",
    x: 20,
    y: 374,
    width: 310,
    height: 196,
    parent: refCard,
    props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: "V1-ManK", characters: "MANUAL THRESHOLD MODE (AUTO OFF)", x: 14, y: 12, parent: manBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.accent, letterSpacing: 1 } });
  text({ name: "V1-ManDesc", characters: "When Auto Sensitivity is OFF, a brass threshold marker snaps directly to your -70 dB .. -10 dB slider.", x: 14, y: 32, width: 282, parent: manBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  rect({ name: "V1-ManMeterBg", x: 14, y: 74, width: 282, height: 12, parent: manBox, props: { fill: C2.elevated, cornerRadius: 6, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: "V1-ManMeterFill", x: 14, y: 74, width: 82, height: 12, parent: manBox, props: { fill: "#6B5744", cornerRadius: 6 } });
  rect({ name: "V1-ManTick", x: 114, y: 69, width: 3, height: 22, parent: manBox, props: { fill: C2.accent, cornerRadius: 1 } });
  rect({ name: "V1-ManGated", x: 14, y: 98, width: 92, height: 18, parent: manBox, props: { fill: C2.warnBg, cornerRadius: 4, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "V1-ManGatedT", characters: "NOISE GATED", x: 24, y: 101, parent: manBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.warn } });
  text({ name: "V1-ManDb", characters: "-52 dB < -45 dB", x: 204, y: 101, parent: manBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  text({ name: "V1-ManSliderL", characters: "Manual Input Threshold", x: 14, y: 130, parent: manBox, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "V1-ManSliderV", characters: "-45 dB", x: 256, y: 130, parent: manBox, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  sliderBar(manBox, "V1-ManSlider", 14, 152, 282, 42);
}

// =========================================================================
// FRAME 2: 02-Studio-Mic-Denoise-Pill (1280x820)
// =========================================================================
{
  const { main } = buildV23Shell("02-Studio-Mic-Denoise-Pill", 1360, "Studio", {
    tagLabel: "STUDIO + TELEMETRY v2.3",
  });

  // Hero Deck
  const hero = bezelCard(main, "V2-Hero", 24, 18, 1028, 294);
  text({ name: "V2-Meta", characters: "NVIDIA NVENC H.264 · LIVE: 1920x1080 · 60 FPS · 12 MBPS", x: 24, y: 18, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent, letterSpacing: 1.4 } });
  rect({ name: "V2-CfgPill", x: 468, y: 12, width: 136, height: 22, parent: hero, props: { fill: C2.accentBg, cornerRadius: 5, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "V2-CfgPillT", characters: "Profile: Default", x: 484, y: 17, parent: hero, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  rect({ name: "V2-GmPill", x: 614, y: 12, width: 106, height: 22, parent: hero, props: { fill: C2.okBg, cornerRadius: 5, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "V2-GmPillT", characters: "Game Mode On", x: 626, y: 17, parent: hero, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok } });

  text({ name: "V2-Title", characters: "Replay Buffer On", x: 24, y: 46, parent: hero, props: { fontFamily: "Playfair Display", fontSize: 40, fill: C2.text } });
  text({ name: "V2-Sub", characters: "Last 0:58 ready in memory (88.2 MB Buffer RAM at 60.0 fps). Press Alt+C to save an Instant Replay.", x: 24, y: 98, parent: hero, props: { fontFamily: "Inter", fontSize: 13, fill: C2.textSecondary } });

  // Compact Replay + Record cards inside hero
  rect({ name: "V2-C1", x: 24, y: 134, width: 478, height: 128, parent: hero, props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "V2-C1T", characters: "Replay Buffer", x: 40, y: 148, parent: hero, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "V2-C1On", x: 132, y: 145, width: 34, height: 18, parent: hero, props: { fill: C2.okBg, cornerRadius: 4, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "V2-C1OnT", characters: "ON", x: 141, y: 148, parent: hero, props: { fontFamily: "Inter", fontSize: 9, fill: C2.ok } });
  text({ name: "V2-C1V", characters: "0:58 / 1:00 (97%)", x: 374, y: 148, parent: hero, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "V2-Pbg", x: 40, y: 174, width: 446, height: 8, parent: hero, props: { fill: C2.elevated, cornerRadius: 4 } });
  rect({ name: "V2-Pf", x: 40, y: 174, width: 428, height: 8, parent: hero, props: { fill: C2.accent, cornerRadius: 4 } });
  rect({ name: "V2-Btn1", x: 40, y: 214, width: 142, height: 32, parent: hero, props: { fill: C2.accent, cornerRadius: 16 } });
  text({ name: "V2-Btn1T", characters: "Save Replay  Alt+C", x: 54, y: 223, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });
  rect({ name: "V2-BtnOff", x: 404, y: 214, width: 82, height: 32, parent: hero, props: { fill: C2.surface, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "V2-BtnOffT", characters: "Turn Off", x: 422, y: 223, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });

  rect({ name: "V2-C2", x: 514, y: 134, width: 478, height: 128, parent: hero, props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "V2-C2T", characters: "Continuous Recording", x: 530, y: 148, parent: hero, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "V2-C2M", characters: "Saves straight to MP4 on disk without using Buffer RAM", x: 530, y: 174, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
  rect({ name: "V2-Rec", x: 806, y: 214, width: 170, height: 32, parent: hero, props: { fill: "#1A1212", cornerRadius: 6, stroke: C2.rec, strokeWeight: 1 } });
  text({ name: "V2-RecT", characters: "Start Recording  Alt+R", x: 824, y: 223, parent: hero, props: { fontFamily: "Inter", fontSize: 11, fill: C2.recText } });

  // Studio Audio Levels Card with quick clickable AI Denoise · On chip
  const mix = bezelCard(main, "V2-AudioMix", 24, 326, 1028, 102, { outerStroke: C2.accent });
  // Left: Game Audio
  rect({ name: "V2-SpkIcon", x: 18, y: 26, width: 38, height: 38, parent: mix, props: { fill: C2.elevated, cornerRadius: 8, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "V2-SpkT", characters: "SPK", x: 26, y: 39, parent: mix, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  text({ name: "V2-G1", characters: "Game Audio", x: 68, y: 22, parent: mix, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "V2-G1V", characters: "On · 100%", x: 420, y: 22, parent: mix, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  sliderBar(mix, "V2-G1S", 68, 46, 412, 100);

  // Right: Microphone + Clickable AI Denoise · On pill
  rect({ name: "V2-MicIcon", x: 516, y: 26, width: 38, height: 38, parent: mix, props: { fill: C2.elevated, cornerRadius: 8, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "V2-MicT", characters: "MIC", x: 525, y: 39, parent: mix, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  text({ name: "V2-M1", characters: "Microphone", x: 566, y: 22, parent: mix, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  // Highlighted AI Denoise · On pill
  rect({ name: "V2-DenoisePill", x: 648, y: 18, width: 122, height: 22, parent: mix, props: { fill: C2.accentBg, cornerRadius: 11, stroke: C2.accent, strokeWeight: 1 } });
  circle({ name: "V2-DenoiseDot", x: 658, y: 26, size: 6, parent: mix, props: { fill: C2.accent } });
  text({ name: "V2-DenoiseTxt", characters: "AI Denoise · On", x: 670, y: 23, parent: mix, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  text({ name: "V2-M1V", characters: "On · 100%", x: 928, y: 22, parent: mix, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  sliderBar(mix, "V2-M1S", 566, 46, 424, 100);

  // Telemetry Stage 03 Preview Section
  text({ name: "V2-TelHead", characters: "Telemetry Stage 03 Preview — Audio & Voice DSP Status", x: 24, y: 446, parent: main, props: { fontFamily: "Playfair Display", fontSize: 24, fill: C2.text } });

  const stage3 = bezelCard(main, "V2-Stage3", 24, 482, 504, 210);
  text({ name: "V2-S3K", characters: "STAGE 03 / AUDIO & SYNC", x: 18, y: 14, parent: stage3, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent, letterSpacing: 1.5 } });
  rect({ name: "V2-S3Chip", x: 296, y: 10, width: 176, height: 22, parent: stage3, props: { fill: C2.okBg, cornerRadius: 5, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "V2-S3ChipT", characters: "AI Denoise Active · VAD 94%", x: 306, y: 15, parent: stage3, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok } });
  text({ name: "V2-S3T", characters: "QPC Clock Alignment   +0.8 ms", x: 18, y: 42, parent: stage3, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });

  const s3Rows = [
    ["System Loopback", "Enabled", C2.ok],
    ["Microphone Mix", "Enabled", C2.ok],
    ["Voice AI Denoise", "Active · VAD 94% (Gate Open)", C2.ok],
    ["Game Mode", "ON (1080p 60fps cap)", C2.textSecondary],
  ];
  s3Rows.forEach(([k, v, col], idx) => {
    const ry = 84 + idx * 26;
    text({ name: `V2-S3RK-${idx}`, characters: k, x: 18, y: ry, parent: stage3, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
    text({ name: `V2-S3RV-${idx}`, characters: v, x: 246, y: ry, parent: stage3, props: { fontFamily: "Inter", fontSize: 11, fill: col } });
  });

  // Pill States Reference Card (right side of bottom row)
  const statesCard = bezelCard(main, "V2-States", 548, 482, 504, 210);
  text({ name: "V2-StH", characters: "Studio Quick Chip States", x: 18, y: 14, parent: statesCard, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "V2-StSub", characters: "One-click live toggle right on the Microphone row — no engine restart.", x: 18, y: 46, parent: statesCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  rect({ name: "V2-StOn", x: 18, y: 82, width: 132, height: 28, parent: statesCard, props: { fill: C2.accentBg, cornerRadius: 14, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "V2-StOnT", characters: "AI Denoise: On", x: 38, y: 90, parent: statesCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  text({ name: "V2-StOnN", characters: "Warm brass #E6C29F accent · Tooltip names active preset", x: 164, y: 90, parent: statesCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  rect({ name: "V2-StOff", x: 18, y: 126, width: 132, height: 28, parent: statesCard, props: { fill: C2.sidebar, cornerRadius: 14, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "V2-StOffT", characters: "AI Denoise: Off", x: 36, y: 134, parent: statesCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
  text({ name: "V2-StOffN", characters: "Muted obsidian chip · Click to re-enable live RNNoise", x: 164, y: 134, parent: statesCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
}

// =========================================================================
// FRAME 3: 03-Settings-Mic-Loopback-AB (1280x820)
// =========================================================================
{
  const { main } = buildV23Shell("03-Settings-Mic-Loopback-AB", 2720, "Settings", {
    tagLabel: "MIC LOOPBACK A/B v2.3",
  });

  text({ name: "V3-Title", characters: "Live Mic Loopback & A/B Comparison", x: 24, y: 18, parent: main, props: { fontFamily: "Playfair Display", fontSize: 32, fill: C2.text } });
  rect({ name: "V3-Badge", x: 832, y: 24, width: 220, height: 24, parent: main, props: { fill: C2.okBg, cornerRadius: 6, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "V3-BadgeT", characters: "WORKS WITH REPLAY BUFFER OFF", x: 844, y: 29, parent: main, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok, letterSpacing: 0.7 } });
  text({ name: "V3-Sub", characters: "Discord-style 1-click headphone audition: switch instantly between After (AI Denoised) and Before (Raw Mic) with zero audio leaks.", x: 24, y: 58, parent: main, props: { fontFamily: "Inter", fontSize: 12, fill: C2.textSecondary } });

  // Left Card: AFTER · AI DENOISED (mode = "processed")
  const afterCard = bezelCard(main, "V3-AfterCard", 24, 88, 504, 412, { outerStroke: C2.accent });
  rect({ name: "V3-AfterPill", x: 20, y: 16, width: 158, height: 22, parent: afterCard, props: { fill: C2.accentBg, cornerRadius: 5, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "V3-AfterPillT", characters: "AFTER · AI DENOISED", x: 32, y: 21, parent: afterCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent, letterSpacing: 0.9 } });
  text({ name: "V3-AfterH", characters: "Clean Processed Audition", x: 20, y: 46, parent: afterCard, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "V3-AfterDesc", characters: "RNNoise + Voice Activity Gate + 80 Hz Rumble Filter active live in your headphones.", x: 20, y: 76, width: 452, parent: afterCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  // Active Control Bar (After selected)
  const afterBar = createFrame({
    name: "V3-AfterBar",
    x: 20,
    y: 106,
    width: 452,
    height: 44,
    parent: afterCard,
    props: { fill: C2.bg, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });
  rect({ name: "V3-AStop", x: 8, y: 8, width: 146, height: 28, parent: afterBar, props: { fill: C2.okBg, cornerRadius: 6, stroke: C2.ok, strokeWeight: 1 } });
  circle({ name: "V3-ADot", x: 18, y: 18, size: 8, parent: afterBar, props: { fill: C2.ok } });
  text({ name: "V3-AStopT", characters: "Testing Live · Stop", x: 32, y: 15, parent: afterBar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.ok } });
  rect({ name: "V3-ASeg", x: 164, y: 8, width: 280, height: 28, parent: afterBar, props: { fill: C2.surface, cornerRadius: 6, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: "V3-ASegOn", x: 167, y: 11, width: 144, height: 22, parent: afterBar, props: { fill: C2.accent, cornerRadius: 5 } });
  text({ name: "V3-ASegOnT", characters: "After · AI Denoised", x: 192, y: 15, parent: afterBar, props: { fontFamily: "Inter", fontSize: 10, fill: C2.bg } });
  text({ name: "V3-ASegOffT", characters: "Before · Raw Mic", x: 332, y: 15, parent: afterBar, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });

  // Sub-box 1: Speaking state
  const speakBox = createFrame({
    name: "V3-SpeakBox",
    x: 20,
    y: 162,
    width: 452,
    height: 96,
    parent: afterCard,
    props: { fill: C2.bg, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: "V3-SpkLbl", characters: "SPEAKING (GATE OPEN)", x: 12, y: 10, parent: speakBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.ok, letterSpacing: 1 } });
  text({ name: "V3-SpkDb", characters: "Input -21 dB -> Output -21 dB (Clean)", x: 202, y: 10, parent: speakBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  rect({ name: "V3-SpkBg", x: 12, y: 34, width: 428, height: 14, parent: speakBox, props: { fill: C2.elevated, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: "V3-SpkIn", x: 12, y: 34, width: 300, height: 14, parent: speakBox, props: { fill: "#6B5744", cornerRadius: 7 } });
  rect({ name: "V3-SpkOut", x: 12, y: 34, width: 300, height: 14, parent: speakBox, props: { fill: C2.ok, cornerRadius: 7 } });
  text({ name: "V3-SpkNote", characters: "Neural VAD 94% · Full voice clarity preserved, background fan removed.", x: 12, y: 60, parent: speakBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });

  // Sub-box 2: Noise Gap state (Gated)
  const gateBox = createFrame({
    name: "V3-GateBox",
    x: 20,
    y: 268,
    width: 452,
    height: 96,
    parent: afterCard,
    props: { fill: C2.bg, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });
  rect({ name: "V3-GateTag", x: 12, y: 8, width: 124, height: 18, parent: gateBox, props: { fill: C2.warnBg, cornerRadius: 4, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "V3-GateTagT", characters: "NOISE GATED (-75 dB)", x: 20, y: 11, parent: gateBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.warn } });
  text({ name: "V3-GateDb", characters: "Input -48 dB -> Output Muted", x: 256, y: 11, parent: gateBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  rect({ name: "V3-GateBg", x: 12, y: 36, width: 428, height: 14, parent: gateBox, props: { fill: C2.elevated, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 } });
  // Bronze ghost input bar shows room noise that was stripped; green output bar is 0px!
  rect({ name: "V3-GateIn", x: 12, y: 36, width: 136, height: 14, parent: gateBox, props: { fill: "#6B5744", cornerRadius: 7 } });
  text({ name: "V3-GateNote", characters: "Bronze ghost shows raw room/keyboard noise (-48 dB); green output drops to 0.", x: 12, y: 62, parent: gateBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });

  text({ name: "V3-AfterSafe", characters: "Use headphones to prevent speaker echo · Auto-stops in 60s or on close", x: 20, y: 378, parent: afterCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });

  // Right Card: BEFORE · RAW MIC (mode = "raw")
  const beforeCard = bezelCard(main, "V3-BeforeCard", 548, 88, 504, 412, { outerStroke: C2.warn });
  rect({ name: "V3-BeforePill", x: 20, y: 16, width: 146, height: 22, parent: beforeCard, props: { fill: C2.warnBg, cornerRadius: 5, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "V3-BeforePillT", characters: "BEFORE · RAW MIC", x: 32, y: 21, parent: beforeCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.warn, letterSpacing: 0.9 } });
  text({ name: "V3-BeforeH", characters: "Instant Raw Bypass Comparison", x: 20, y: 46, parent: beforeCard, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "V3-BeforeDesc", characters: "Click Before · Raw Mic to hear unprocessed room noise & keyboard clacks without stopping loopback.", x: 20, y: 76, width: 452, parent: beforeCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  // Active Control Bar (Before selected)
  const beforeBar = createFrame({
    name: "V3-BeforeBar",
    x: 20,
    y: 106,
    width: 452,
    height: 44,
    parent: beforeCard,
    props: { fill: C2.bg, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });
  rect({ name: "V3-BStop", x: 8, y: 8, width: 146, height: 28, parent: beforeBar, props: { fill: C2.okBg, cornerRadius: 6, stroke: C2.ok, strokeWeight: 1 } });
  circle({ name: "V3-BDot", x: 18, y: 18, size: 8, parent: beforeBar, props: { fill: C2.ok } });
  text({ name: "V3-BStopT", characters: "Testing Live · Stop", x: 32, y: 15, parent: beforeBar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.ok } });
  rect({ name: "V3-BSeg", x: 164, y: 8, width: 280, height: 28, parent: beforeBar, props: { fill: C2.surface, cornerRadius: 6, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: "V3-BSegOffT", characters: "After · AI Denoised", x: 182, y: 15, parent: beforeBar, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  rect({ name: "V3-BSegOn", x: 314, y: 11, width: 127, height: 22, parent: beforeBar, props: { fill: C2.warnBg, cornerRadius: 5, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "V3-BSegOnT", characters: "Before · Raw Mic", x: 332, y: 15, parent: beforeBar, props: { fontFamily: "Inter", fontSize: 10, fill: C2.warn } });

  // Raw Noise Floor Box
  const rawBox = createFrame({
    name: "V3-RawBox",
    x: 20,
    y: 162,
    width: 452,
    height: 96,
    parent: beforeCard,
    props: { fill: C2.bg, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });
  rect({ name: "V3-RawTag", x: 12, y: 8, width: 92, height: 18, parent: rawBox, props: { fill: C2.warnBg, cornerRadius: 4, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "V3-RawTagT", characters: "RAW BYPASS", x: 22, y: 11, parent: rawBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.warn } });
  text({ name: "V3-RawDb", characters: "Input -48 dB -> Output -48 dB (Audible)", x: 202, y: 11, parent: rawBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.warn } });
  rect({ name: "V3-RawBg", x: 12, y: 36, width: 428, height: 14, parent: rawBox, props: { fill: C2.elevated, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: "V3-RawFill", x: 12, y: 36, width: 136, height: 14, parent: rawBox, props: { fill: C2.warn, cornerRadius: 7 } });
  text({ name: "V3-RawNote", characters: "Room fan hum (-48 dB) and keyboard clicks pass straight through unattenuated.", x: 12, y: 62, parent: rawBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });

  // Idle / Ready State Box
  const idleBox = createFrame({
    name: "V3-IdleBox",
    x: 20,
    y: 268,
    width: 452,
    height: 96,
    parent: beforeCard,
    props: { fill: C2.bg, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: "V3-IdleK", characters: "IDLE / READY STATE (DEFAULT)", x: 12, y: 10, parent: idleBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1 } });
  rect({ name: "V3-IdleBtn", x: 12, y: 32, width: 148, height: 28, parent: idleBox, props: { fill: C2.accentBg, cornerRadius: 6, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "V3-IdleBtnT", characters: "Test Mic (Loopback)", x: 28, y: 39, parent: idleBox, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  text({ name: "V3-IdleHint", characters: "1-click start into AI Denoised (or click either A/B pill directly).", x: 172, y: 39, width: 268, parent: idleBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  text({ name: "V3-IdleSub", characters: "Zero background audio streams or polling when test is OFF.", x: 12, y: 70, parent: idleBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });

  text({ name: "V3-BeforeSafe", characters: "Use headphones to prevent speaker echo · Auto-stops in 60s or on close", x: 20, y: 378, parent: beforeCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });

  // Bottom Full-Width Spec Card: Zero-Leak Safety & Lifecycle Contract
  const lifeCard = bezelCard(main, "V3-LifeCard", 24, 514, 1028, 178);
  text({ name: "V3-LifeH", characters: "Zero-Leak Lifecycle & IPC Contract", x: 20, y: 14, parent: lifeCard, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "V3-LifeSub", characters: "Designed for competitive gamers: microphone loopback can never stay stuck open in headphones.", x: 20, y: 44, parent: lifeCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  const lifeItems = [
    { k: "01 · WORKS ANYTIME", v: "Runs even when Replay Buffer is OFF and Capture Microphone is disabled.", x: 20 },
    { k: "02 · 60S WATCHDOG SYNC", v: "Backend auto-stops after 60s; 110ms meter poll syncs UI back to Test Mic.", x: 274 },
    { k: "03 · AUTO-STOP ON EXIT", v: "Stops immediately on tab switch, window hide, minimize-to-tray, or close.", x: 528 },
    { k: "04 · SHARED IPC CONTRACT", v: "set_mic_test_mode(\"off\" | \"processed\" | \"raw\") -> MicMeterSnapshot.", x: 782 },
  ];
  lifeItems.forEach((it, idx) => {
    rect({ name: `V3-LBox-${idx}`, x: it.x, y: 74, width: 234, height: 82, parent: lifeCard, props: { fill: C2.sidebar, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 } });
    text({ name: `V3-LK-${idx}`, characters: it.k, x: it.x + 12, y: 86, parent: lifeCard, props: { fontFamily: "Inter", fontSize: 9, fill: C2.accent, letterSpacing: 1 } });
    text({ name: `V3-LV-${idx}`, characters: it.v, x: it.x + 12, y: 106, width: 210, parent: lifeCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  });
}

// =========================================================================
// PAGE 5: Soundboard v2.4
// =========================================================================
const soundboardPage = addPage("Soundboard v2.4", "#050504");

function buildV24Shell(frameName, xOffset, activeNav, opts = {}) {
  const root = createFrame({
    name: frameName,
    x: xOffset,
    y: 0,
    width: 1280,
    height: 800,
    parent: soundboardPage,
    props: { fill: C2.bg, clip: true },
  });

  // 38px TitleBar
  const titlebar = createFrame({
    name: `${frameName}-TitleBar`,
    x: 0,
    y: 0,
    width: 1280,
    height: 38,
    parent: root,
    props: { fill: C2.sidebar },
  });
  rect({ name: `${frameName}-TbDiv`, x: 0, y: 37, width: 1280, height: 1, parent: titlebar, props: { fill: C2.divider } });
  text({ name: `${frameName}-TbBrand`, characters: "KAGE STUDIO", x: 16, y: 12, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary, letterSpacing: 2 } });

  rect({
    name: `${frameName}-TbPill`,
    x: 124,
    y: 7,
    width: 128,
    height: 24,
    parent: titlebar,
    props: { fill: C2.okBg, cornerRadius: 6, stroke: C2.ok, strokeWeight: 1 },
  });
  circle({ name: `${frameName}-TbDot`, x: 134, y: 16, size: 6, parent: titlebar, props: { fill: C2.ok } });
  text({ name: `${frameName}-TbPillTxt`, characters: "Replay On · 58s", x: 146, y: 12, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.ok } });

  text({
    name: `${frameName}-TbSpec`,
    characters: opts.specText ?? "1920x1080 · 60 fps · 12 Mbps",
    x: 266,
    y: 12,
    parent: titlebar,
    props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted },
  });

  rect({
    name: `${frameName}-TagBadge`,
    x: 802,
    y: 7,
    width: 212,
    height: 24,
    parent: titlebar,
    props: { fill: C2.accentBg, cornerRadius: 6, stroke: C2.accent, strokeWeight: 1 },
  });
  text({
    name: `${frameName}-TagTxt`,
    characters: opts.tagLabel ?? "SOUNDBOARD v2.4",
    x: 818,
    y: 12,
    parent: titlebar,
    props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent, letterSpacing: 1 },
  });

  rect({ name: `${frameName}-TbFolder`, x: 1030, y: 6, width: 100, height: 26, parent: titlebar, props: { fill: C2.surface, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${frameName}-TbFolderTxt`, characters: "Clips Folder", x: 1048, y: 12, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  text({ name: `${frameName}-TbWin`, characters: "_    []    x", x: 1188, y: 11, parent: titlebar, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  // 204px Sidebar (height 694)
  const sidebar = createFrame({
    name: `${frameName}-Sidebar`,
    x: 0,
    y: 38,
    width: 204,
    height: 694,
    parent: root,
    props: { fill: C2.sidebar },
  });
  rect({ name: `${frameName}-SbDiv`, x: 203, y: 0, width: 1, height: 694, parent: sidebar, props: { fill: C2.divider } });
  rect({ name: `${frameName}-SbLogo`, x: 14, y: 16, width: 32, height: 32, parent: sidebar, props: { fill: C2.surface, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: `${frameName}-SbLogoK`, characters: "K", x: 25, y: 22, parent: sidebar, props: { fontFamily: "Playfair Display", fontSize: 18, fill: C2.accent } });
  text({ name: `${frameName}-SbName`, characters: "KAGE", x: 56, y: 14, parent: sidebar, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: `${frameName}-SbSub`, characters: "INSTANT REPLAY", x: 56, y: 38, parent: sidebar, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1.4 } });

  const navs = ["Studio", "Library", "Profiles", "Soundboard", "Telemetry", "Settings"];
  navs.forEach((label, idx) => {
    const ny = 68 + idx * 36;
    const active = label === activeNav;
    if (active) {
      rect({
        name: `${frameName}-NavAct-${label}`,
        x: 12,
        y: ny,
        width: 180,
        height: 32,
        parent: sidebar,
        props: { fill: C2.elevated, cornerRadius: 10, stroke: C2.borderControl, strokeWeight: 1 },
      });
    }
    text({
      name: `${frameName}-NavLbl-${label}`,
      characters: label,
      x: 28,
      y: ny + 8,
      parent: sidebar,
      props: { fontFamily: "Inter", fontSize: 13, fill: active ? C2.text : C2.textSecondary },
    });
    if (label === "Library") {
      rect({ name: `${frameName}-NavBadge`, x: 158, y: ny + 6, width: 24, height: 20, parent: sidebar, props: { fill: C2.surface, cornerRadius: 5, stroke: C2.divider, strokeWeight: 1 } });
      text({ name: `${frameName}-NavBadgeTxt`, characters: "4", x: 167, y: ny + 9, parent: sidebar, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
    }
  });

  // Active Config Card
  const cfgCard = createFrame({
    name: `${frameName}-SbCfg`,
    x: 12,
    y: 298,
    width: 180,
    height: 82,
    parent: sidebar,
    props: { fill: C2.surface, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: `${frameName}-SbCfgK`, characters: "ACTIVE CONFIG", x: 12, y: 10, parent: cfgCard, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1.2 } });
  text({ name: `${frameName}-SbCfgV`, characters: "Profile: Default", x: 12, y: 25, parent: cfgCard, props: { fontFamily: "Inter", fontSize: 12, fill: C2.accent } });
  text({ name: `${frameName}-SbCfgLive`, characters: "Live: 1080p · 60 fps · 12 Mbps", x: 12, y: 44, parent: cfgCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  text({ name: `${frameName}-SbCfgOk`, characters: opts.vmicSidebarLabel ?? "Virtual Mic: Off", x: 12, y: 61, parent: cfgCard, props: { fontFamily: "Inter", fontSize: 10, fill: opts.vmicSidebarColor ?? C2.textMuted } });

  // Bottom Hardware Card
  const hw = createFrame({
    name: `${frameName}-SbHw`,
    x: 12,
    y: 570,
    width: 180,
    height: 112,
    parent: sidebar,
    props: { fill: C2.surface, cornerRadius: 12, stroke: C2.divider, strokeWeight: 1 },
  });
  [
    ["Encoder", "NVIDIA NVENC", C2.text],
    ["Buffer RAM", "88.2 MB", C2.textSecondary],
    ["App RAM", "36.4 MB", C2.textSecondary],
    ["Disk Free", "184.0 GB", C2.text],
  ].forEach(([k, v, col], idx) => {
    const ry = 12 + idx * 23;
    text({ name: `${frameName}-HwK-${idx}`, characters: k, x: 12, y: ry, parent: hw, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
    text({ name: `${frameName}-HwV-${idx}`, characters: v, x: 90, y: ry, parent: hw, props: { fontFamily: "Inter", fontSize: 11, fill: col } });
  });

  // 68px Bottom TransportBar
  const tb = createFrame({
    name: `${frameName}-TransportBar`,
    x: 0,
    y: 732,
    width: 1280,
    height: 68,
    parent: root,
    props: { fill: C2.sidebar },
  });
  rect({ name: `${frameName}-TrDiv`, x: 0, y: 0, width: 1280, height: 1, parent: tb, props: { fill: C2.divider } });
  circle({ name: `${frameName}-TrDot`, x: 18, y: 21, size: 8, parent: tb, props: { fill: C2.ok } });
  text({ name: `${frameName}-TrMain`, characters: "Replay Buffer On · 58s / 60s (97%)", x: 34, y: 17, parent: tb, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: `${frameName}-TrSub`, characters: opts.transportSub ?? "60 fps · 12 Mbps · Buffer RAM 88.2 MB", x: 34, y: 38, parent: tb, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });

  rect({ name: `${frameName}-TrSave`, x: 800, y: 16, width: 162, height: 36, parent: tb, props: { fill: C2.accent, cornerRadius: 18 } });
  text({ name: `${frameName}-TrSaveTxt`, characters: "Save Replay  Alt+C", x: 820, y: 26, parent: tb, props: { fontFamily: "Inter", fontSize: 12, fill: C2.bg } });
  rect({ name: `${frameName}-TrRec`, x: 974, y: 16, width: 116, height: 36, parent: tb, props: { fill: "#1A1212", cornerRadius: 6, stroke: C2.rec, strokeWeight: 1 } });
  text({ name: `${frameName}-TrRecTxt`, characters: "REC  Alt+R", x: 996, y: 26, parent: tb, props: { fontFamily: "Inter", fontSize: 12, fill: C2.recText } });
  rect({ name: `${frameName}-TrTog`, x: 1102, y: 16, width: 162, height: 36, parent: tb, props: { fill: C2.surface, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${frameName}-TrTogTxt`, characters: "Buffer Off  Alt+Shift+C", x: 1116, y: 26, parent: tb, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });

  const main = createFrame({
    name: `${frameName}-Main`,
    x: 204,
    y: 38,
    width: 1076,
    height: 694,
    parent: root,
    props: { fill: C2.bg, clip: true },
  });

  return { root, main };
}

// =========================================================================
// SB-01-Empty-Setup (1280x800)
// =========================================================================
function buildSetupFrame(id, frameName, xOffset, t) {
  const { main } = buildV24Shell(frameName, xOffset, "Soundboard", {
    tagLabel: t.tag,
    vmicSidebarLabel: "Virtual Mic: Off",
    vmicSidebarColor: C2.textMuted,
  });

  text({ name: `${id}-Title`, characters: "Soundboard", x: 24, y: 12, parent: main, props: { fontFamily: "Playfair Display", fontSize: 32, fill: C2.text } });
  text({ name: `${id}-Sub`, characters: t.sub, x: 24, y: 50, parent: main, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  // Top-right master switches strip (both Off)
  const swBar = createFrame({
    name: `${id}-MasterBar`,
    x: 644,
    y: 14,
    width: 408,
    height: 44,
    parent: main,
    props: { fill: C2.surface, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: `${id}-SbLbl`, characters: "Soundboard", x: 16, y: 15, parent: swBar, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  togglePill(swBar, `${id}-SbSw`, 104, 9, false);
  rect({ name: `${id}-SwDiv`, x: 192, y: 10, width: 1, height: 24, parent: swBar, props: { fill: C2.divider } });
  text({ name: `${id}-VmLbl`, characters: "Virtual Mic", x: 210, y: 15, parent: swBar, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  togglePill(swBar, `${id}-VmSw`, 292, 9, false);
  rect({ name: `${id}-IdleBadge`, x: 370, y: 13, width: 28, height: 18, parent: swBar, props: { fill: C2.sidebar, cornerRadius: 4, stroke: C2.divider, strokeWeight: 1 } });
  text({ name: `${id}-IdleBadgeT`, characters: "Off", x: 376, y: 16, parent: swBar, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted } });

  // Expanded Setup Guide Card
  const guideCard = bezelCard(main, `${id}-GuideCard`, 24, 74, 1028, 424);
  text({ name: `${id}-GuideH`, characters: "Setup Guide", x: 18, y: 10, parent: guideCard, props: { fontFamily: "Playfair Display", fontSize: 20, fill: C2.text } });
  rect({ name: `${id}-GuidePill`, x: 136, y: 13, width: 92, height: 20, parent: guideCard, props: { fill: C2.warnBg, cornerRadius: 5, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: `${id}-GuidePillT`, characters: "Setup needed", x: 146, y: 17, parent: guideCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.warn } });
  text({ name: `${id}-GuideSub`, characters: "Follow these 6 steps once so friends hear your voice and sounds.", x: 242, y: 17, parent: guideCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  rect({ name: `${id}-HideBtn`, x: 914, y: 10, width: 84, height: 26, parent: guideCard, props: { fill: C2.sidebar, cornerRadius: 7, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${id}-HideBtnT`, characters: "Hide guide", x: 929, y: 17, parent: guideCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });

  // Left Column: Steps 1, 2, 3
  // Step 1
  const st1 = createFrame({ name: `${id}-Step1`, x: 18, y: 46, width: 482, height: 84, parent: guideCard, props: { fill: C2.sidebar, cornerRadius: 9, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: `${id}-St1NumBg`, x: 12, y: 12, width: 22, height: 22, parent: st1, props: { fill: C2.accentBg, cornerRadius: 11, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: `${id}-St1Num`, characters: "1", x: 20, y: 16, parent: st1, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  text({ name: `${id}-St1Title`, characters: "Install VB-Audio Virtual Cable", x: 42, y: 14, parent: st1, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: `${id}-St1Desc`, characters: t.install, x: 42, y: 36, width: 286, parent: st1, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  rect({ name: `${id}-St1Btn`, x: 340, y: 26, width: 130, height: 30, parent: st1, props: { fill: C2.accentBg, cornerRadius: 7, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: `${id}-St1BtnT`, characters: "Download VB-Cable", x: 355, y: 35, parent: st1, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });

  // Step 2
  const st2 = createFrame({ name: `${id}-Step2`, x: 18, y: 140, width: 482, height: 84, parent: guideCard, props: { fill: C2.sidebar, cornerRadius: 9, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: `${id}-St2NumBg`, x: 12, y: 12, width: 22, height: 22, parent: st2, props: { fill: C2.warnBg, cornerRadius: 11, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: `${id}-St2Num`, characters: "2", x: 20, y: 16, parent: st2, props: { fontFamily: "Inter", fontSize: 10, fill: C2.warn } });
  text({ name: `${id}-St2Title`, characters: "Check VB-Cable detection", x: 42, y: 14, parent: st2, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: `${id}-St2Stat`, x: 42, y: 42, width: 158, height: 26, parent: st2, props: { fill: C2.warnBg, cornerRadius: 6, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: `${id}-St2StatT`, characters: "VB-Cable not detected", x: 54, y: 49, parent: st2, props: { fontFamily: "Inter", fontSize: 10, fill: C2.warn } });
  rect({ name: `${id}-St2Btn`, x: 210, y: 42, width: 82, height: 26, parent: st2, props: { fill: C2.surface, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${id}-St2BtnT`, characters: "Re-check", x: 227, y: 49, parent: st2, props: { fontFamily: "Inter", fontSize: 10, fill: C2.text } });

  // Step 3
  const st3 = createFrame({ name: `${id}-Step3`, x: 18, y: 234, width: 482, height: 92, parent: guideCard, props: { fill: C2.sidebar, cornerRadius: 9, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: `${id}-St3NumBg`, x: 12, y: 12, width: 22, height: 22, parent: st3, props: { fill: C2.elevated, cornerRadius: 11, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${id}-St3Num`, characters: "3", x: 20, y: 16, parent: st3, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  text({ name: `${id}-St3Title`, characters: "Turn on Virtual Mic in KAGE", x: 42, y: 14, parent: st3, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: `${id}-St3Desc`, characters: "Pick your real microphone and turn Virtual Mic on. Your AI Denoise settings from Settings apply automatically.", x: 42, y: 36, width: 424, parent: st3, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });

  // Right Column: Steps 4, 5, 6
  // Step 4 (Discord)
  const st4 = createFrame({ name: `${id}-Step4`, x: 514, y: 46, width: 484, height: 104, parent: guideCard, props: { fill: C2.sidebar, cornerRadius: 9, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: `${id}-St4NumBg`, x: 12, y: 12, width: 22, height: 22, parent: st4, props: { fill: C2.elevated, cornerRadius: 11, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${id}-St4Num`, characters: "4", x: 19, y: 16, parent: st4, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  text({ name: `${id}-St4Title`, characters: t.discord, x: 42, y: 14, parent: st4, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({
    name: `${id}-St4Desc`,
    characters: "Settings -> Voice -> Input Device. Required: set Input Mode to Voice Activity and turn off Discord Krisp (KAGE AI Denoise already cleans your mic; Krisp would filter sounds out).",
    x: 42,
    y: 36,
    width: 428,
    parent: st4,
    props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary },
  });

  // Step 5 (Valorant)
  const st5 = createFrame({ name: `${id}-Step5`, x: 514, y: 160, width: 484, height: 102, parent: guideCard, props: { fill: C2.sidebar, cornerRadius: 9, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: `${id}-St5NumBg`, x: 12, y: 12, width: 22, height: 22, parent: st5, props: { fill: C2.elevated, cornerRadius: 11, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${id}-St5Num`, characters: "5", x: 19, y: 16, parent: st5, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  text({ name: `${id}-St5Title`, characters: t.game, x: 42, y: 14, parent: st5, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({
    name: `${id}-St5Desc`,
    characters: "Required for teammates to hear sounds: use open mic / voice activation instead of push-to-talk. With push-to-talk, sounds only go through while the talk key is held — KAGE cannot change that.",
    x: 42,
    y: 36,
    width: 428,
    parent: st5,
    props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary },
  });

  // Step 6 (Test chime)
  const st6 = createFrame({ name: `${id}-Step6`, x: 514, y: 272, width: 484, height: 54, parent: guideCard, props: { fill: C2.sidebar, cornerRadius: 9, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: `${id}-St6NumBg`, x: 12, y: 15, width: 22, height: 22, parent: st6, props: { fill: C2.elevated, cornerRadius: 11, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${id}-St6Num`, characters: "6", x: 19, y: 19, parent: st6, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  text({ name: `${id}-St6Title`, characters: "Test your sound", x: 42, y: 10, parent: st6, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: `${id}-St6Desc`, characters: "Plays a short chime into Virtual Mic and headphones.", x: 42, y: 28, parent: st6, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
  rect({ name: `${id}-St6Btn`, x: 392, y: 13, width: 78, height: 28, parent: st6, props: { fill: C2.accentBg, cornerRadius: 7, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: `${id}-St6BtnT`, characters: "Test", x: 419, y: 21, parent: st6, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });

  // Warning box about silence
  const warnBox = createFrame({
    name: `${id}-SilenceWarn`,
    x: 18,
    y: 338,
    width: 980,
    height: 58,
    parent: guideCard,
    props: { fill: C2.warnBg, cornerRadius: 8, stroke: C2.warn, strokeWeight: 1 },
  });
  text({ name: `${id}-WarnK`, characters: "IMPORTANT", x: 14, y: 10, parent: warnBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.warn, letterSpacing: 1.2 } });
  text({
    name: `${id}-WarnT`,
    characters: "If KAGE is closed or Virtual Mic is off, your friends will hear silence. Switch Discord back to your real mic, or keep KAGE running.",
    x: 14,
    y: 28,
    width: 952,
    parent: warnBox,
    props: { fontFamily: "Inter", fontSize: 11, fill: C2.text },
  });

  // Empty Slot Grid Card
  const emptyCard = bezelCard(main, `${id}-SlotsCard`, 24, 510, 1028, 172);
  text({ name: `${id}-SlotsH`, characters: "Sound Slots", x: 18, y: 10, parent: emptyCard, props: { fontFamily: "Playfair Display", fontSize: 20, fill: C2.text } });
  text({ name: `${id}-SlotsCount`, characters: "0 sounds", x: 140, y: 16, parent: emptyCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });

  text({ name: `${id}-StopLbl`, characters: "Stop all hotkey", x: 670, y: 16, parent: emptyCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  rect({ name: `${id}-StopKey`, x: 762, y: 10, width: 70, height: 26, parent: emptyCard, props: { fill: C2.elevated, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: `${id}-StopKeyT`, characters: t.stopAll.label, x: t.stopAll.x, y: 17, parent: emptyCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  rect({ name: `${id}-AddTopBtn`, x: 846, y: 10, width: 152, height: 28, parent: emptyCard, props: { fill: C2.accent, cornerRadius: 14 } });
  text({ name: `${id}-AddTopBtnT`, characters: "+ Add sound", x: 884, y: 18, parent: emptyCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });

  const emptyBox = createFrame({
    name: `${id}-EmptyBox`,
    x: 18,
    y: 48,
    width: 980,
    height: 98,
    parent: emptyCard,
    props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: `${id}-EmptyTitle`, characters: "No sounds added yet", x: 422, y: 16, parent: emptyBox, props: { fontFamily: "Inter", fontSize: 13, fill: C2.text } });
  text({ name: `${id}-EmptyHint`, characters: t.empty, x: 222, y: 38, parent: emptyBox, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
  rect({ name: `${id}-EmptyBtn`, x: 428, y: 60, width: 124, height: 28, parent: emptyBox, props: { fill: C2.accent, cornerRadius: 14 } });
  text({ name: `${id}-EmptyBtnT`, characters: "Add sound", x: 460, y: 68, parent: emptyBox, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });
}

buildSetupFrame("SB-01", "SB-01-Empty-Setup", 0, {
  tag: "SOUNDBOARD v2.4 · SETUP",
  sub: "Play sounds to Discord, Valorant, and your headphones. Zero CPU or RAM when off.",
  install: "Download and install the free driver, then restart Windows if the installer asks.",
  discord: "Discord: Input = CABLE Output (VB-Audio Virtual Cable)",
  game: "Valorant: Voice Chat Input = CABLE Output",
  stopAll: { label: "Alt+0", x: 781 },
  empty: "Add WAV, MP3, OGG, or FLAC sounds up to 15 seconds and pick a hotkey with Alt, Ctrl, or Win.",
});

// =========================================================================
// SB-02-Ready (1280x800)
// =========================================================================
{
  const { main } = buildV24Shell("SB-02-Ready", 1360, "Soundboard", {
    tagLabel: "SOUNDBOARD v2.4 · READY",
    specText: "1920x1080 · 60 fps · 12 Mbps · Virtual Mic Running",
    vmicSidebarLabel: "Virtual Mic: Running",
    vmicSidebarColor: C2.ok,
    transportSub: "60 fps · 12 Mbps · Virtual Mic Running · 6 sounds",
  });

  text({ name: "SB-02-Title", characters: "Soundboard", x: 24, y: 12, parent: main, props: { fontFamily: "Playfair Display", fontSize: 32, fill: C2.text } });
  text({ name: "SB-02-Sub", characters: "Press a slot hotkey in-game to play sounds to Discord, Valorant, and your headphones.", x: 24, y: 48, parent: main, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  // Top-right master switches strip (both On)
  const swBar = createFrame({
    name: "SB-02-MasterBar",
    x: 616,
    y: 14,
    width: 436,
    height: 44,
    parent: main,
    props: { fill: C2.surface, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: "SB-02-SbLbl", characters: "Soundboard", x: 16, y: 15, parent: swBar, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  togglePill(swBar, "SB-02-SbSw", 104, 9, true);
  rect({ name: "SB-02-SwDiv", x: 192, y: 10, width: 1, height: 24, parent: swBar, props: { fill: C2.divider } });
  text({ name: "SB-02-VmLbl", characters: "Virtual Mic", x: 210, y: 15, parent: swBar, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  togglePill(swBar, "SB-02-VmSw", 292, 9, true);
  rect({ name: "SB-02-RunPill", x: 370, y: 12, width: 54, height: 20, parent: swBar, props: { fill: C2.okBg, cornerRadius: 5, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "SB-02-RunPillT", characters: "Live", x: 386, y: 16, parent: swBar, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok } });

  // Collapsed Setup Guide bar with "Setup complete"
  const guideCollapsed = createFrame({
    name: "SB-02-GuideCollapsed",
    x: 24,
    y: 70,
    width: 1028,
    height: 42,
    parent: main,
    props: { fill: C2.surface, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 },
  });
  rect({ name: "SB-02-CompletePill", x: 14, y: 10, width: 112, height: 22, parent: guideCollapsed, props: { fill: C2.okBg, cornerRadius: 5, stroke: C2.ok, strokeWeight: 1 } });
  circle({ name: "SB-02-CompleteDot", x: 24, y: 18, size: 6, parent: guideCollapsed, props: { fill: C2.ok } });
  text({ name: "SB-02-CompleteT", characters: "Setup complete", x: 36, y: 15, parent: guideCollapsed, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok } });
  text({ name: "SB-02-CompleteInfo", characters: "VB-Cable detected · Virtual Mic running · Discord & Valorant receive voice + sounds.", x: 140, y: 15, parent: guideCollapsed, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  rect({ name: "SB-02-TestBtn", x: 842, y: 8, width: 72, height: 26, parent: guideCollapsed, props: { fill: C2.accentBg, cornerRadius: 6, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "SB-02-TestBtnT", characters: "Test", x: 866, y: 15, parent: guideCollapsed, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  rect({ name: "SB-02-ShowGuideBtn", x: 924, y: 8, width: 90, height: 26, parent: guideCollapsed, props: { fill: C2.sidebar, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "SB-02-ShowGuideT", characters: "Show guide", x: 938, y: 15, parent: guideCollapsed, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });

  // Left Middle Card: Virtual Mic (Running)
  const vmCard = bezelCard(main, "SB-02-VirtualMicCard", 24, 122, 504, 176);
  text({ name: "SB-02-VmH", characters: "Virtual Mic", x: 16, y: 10, parent: vmCard, props: { fontFamily: "Playfair Display", fontSize: 20, fill: C2.text } });
  rect({ name: "SB-02-VmStat", x: 124, y: 13, width: 70, height: 20, parent: vmCard, props: { fill: C2.okBg, cornerRadius: 5, stroke: C2.ok, strokeWeight: 1 } });
  circle({ name: "SB-02-VmStatDot", x: 133, y: 20, size: 6, parent: vmCard, props: { fill: C2.ok } });
  text({ name: "SB-02-VmStatT", characters: "Running", x: 144, y: 17, parent: vmCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.ok } });
  togglePill(vmCard, "SB-02-VmCardSw", 408, 10, true);

  rect({ name: "SB-02-MicSel", x: 16, y: 46, width: 460, height: 30, parent: vmCard, props: { fill: C2.bg, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "SB-02-MicSelT", characters: "Shure MV7 USB Microphone (Default)", x: 28, y: 54, parent: vmCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "SB-02-MicSelArr", characters: "v", x: 458, y: 54, parent: vmCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });

  const meterBox = createFrame({
    name: "SB-02-MeterBox",
    x: 16,
    y: 86,
    width: 460,
    height: 64,
    parent: vmCard,
    props: { fill: C2.bg, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: "SB-02-MeterK", characters: "MIC LEVEL · AI DENOISE ON", x: 12, y: 9, parent: meterBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1 } });
  rect({ name: "SB-02-MeterVoice", x: 176, y: 7, width: 84, height: 16, parent: meterBox, props: { fill: C2.okBg, cornerRadius: 4, stroke: C2.ok, strokeWeight: 1 } });
  text({ name: "SB-02-MeterVoiceT", characters: "VOICE ACTIVE", x: 184, y: 10, parent: meterBox, props: { fontFamily: "Inter", fontSize: 8, fill: C2.ok } });
  text({ name: "SB-02-MeterDb", characters: "-22 dB", x: 410, y: 9, parent: meterBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  rect({ name: "SB-02-MeterBg", x: 12, y: 30, width: 436, height: 10, parent: meterBox, props: { fill: C2.elevated, cornerRadius: 5, stroke: C2.divider, strokeWeight: 1 } });
  rect({ name: "SB-02-MeterFloor", x: 12, y: 30, width: 152, height: 10, parent: meterBox, props: { fill: "#6B5744", cornerRadius: 5 } });
  rect({ name: "SB-02-MeterOut", x: 12, y: 30, width: 286, height: 10, parent: meterBox, props: { fill: C2.ok, cornerRadius: 5 } });
  text({ name: "SB-02-MeterHint", characters: "Sent to CABLE Input · Restores automatically when KAGE launches", x: 12, y: 46, parent: meterBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted } });

  // Right Middle Card: Audio & Monitor
  const audCard = bezelCard(main, "SB-02-AudioCard", 548, 122, 504, 176);
  text({ name: "SB-02-MonLbl", characters: "Hear sounds myself", x: 16, y: 12, parent: audCard, props: { fontFamily: "Inter", fontSize: 13, fill: C2.text } });
  text({ name: "SB-02-MonHint", characters: "Plays to your headphones (monitored sounds also appear in saved clips).", x: 16, y: 31, width: 376, parent: audCard, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  togglePill(audCard, "SB-02-MonSw", 408, 10, true);

  rect({ name: "SB-02-AudDiv", x: 16, y: 52, width: 460, height: 1, parent: audCard, props: { fill: C2.divider } });

  text({ name: "SB-02-VolMeLbl", characters: "Volume for me", x: 16, y: 62, parent: audCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "SB-02-VolMeVal", characters: "80%", x: 448, y: 62, parent: audCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  sliderBar(audCard, "SB-02-VolMeSlider", 16, 80, 460, 80);

  text({ name: "SB-02-VolFrLbl", characters: "Volume to friends", x: 16, y: 108, parent: audCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
  text({ name: "SB-02-VolFrVal", characters: "80%", x: 448, y: 108, parent: audCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  sliderBar(audCard, "SB-02-VolFrSlider", 16, 126, 460, 80);

  // Bottom Sound Slots Grid Card (6 slot cards)
  const slotsCard = bezelCard(main, "SB-02-SlotsCard", 24, 308, 1028, 374);
  text({ name: "SB-02-SlotsH", characters: "Sound Slots", x: 18, y: 10, parent: slotsCard, props: { fontFamily: "Playfair Display", fontSize: 20, fill: C2.text } });
  text({ name: "SB-02-SlotsMeta", characters: "6 sounds", x: 140, y: 16, parent: slotsCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });

  text({ name: "SB-02-StopLbl", characters: "Stop all hotkey", x: 590, y: 16, parent: slotsCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  rect({ name: "SB-02-StopChip", x: 682, y: 10, width: 70, height: 26, parent: slotsCard, props: { fill: C2.elevated, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "SB-02-StopChipT", characters: "Alt+0", x: 701, y: 17, parent: slotsCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  rect({ name: "SB-02-StopBtn", x: 762, y: 10, width: 88, height: 26, parent: slotsCard, props: { fill: C2.recBg, cornerRadius: 6, stroke: C2.rec, strokeWeight: 1 } });
  text({ name: "SB-02-StopBtnT", characters: "Stop all", x: 785, y: 17, parent: slotsCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.recText } });
  rect({ name: "SB-02-AddBtn", x: 860, y: 9, width: 138, height: 28, parent: slotsCard, props: { fill: C2.accent, cornerRadius: 14 } });
  text({ name: "SB-02-AddBtnT", characters: "+ Add sound", x: 891, y: 17, parent: slotsCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });

  const sampleSlots = [
    { name: "Airhorn", file: "airhorn.wav · 0:03", key: "Alt+1", vol: 100, playing: true },
    { name: "Clutch Bell", file: "clutch_bell.mp3 · 0:02", key: "Alt+2", vol: 85, playing: false },
    { name: "Vine Boom", file: "vine_boom.ogg · 0:01", key: "Alt+3", vol: 90, playing: false },
    { name: "Sad Trombone", file: "sad_trombone.wav · 0:04", key: "Alt+4", vol: 75, playing: false },
    { name: "Victory Horn", file: "victory_horn.flac · 0:05", key: "Alt+5", vol: 100, playing: false },
    { name: "Bruh", file: "bruh.mp3 · 0:01", key: "Alt+6", vol: 80, playing: false },
  ];

  sampleSlots.forEach((slot, idx) => {
    const col = idx % 3;
    const row = Math.floor(idx / 3);
    const sx = 18 + col * 331;
    const sy = 50 + row * 154;
    const card = createFrame({
      name: `SB-02-Slot-${idx}`,
      x: sx,
      y: sy,
      width: 318,
      height: 142,
      parent: slotsCard,
      props: {
        fill: C2.sidebar,
        cornerRadius: 10,
        stroke: slot.playing ? C2.accent : C2.divider,
        strokeWeight: 1,
      },
    });
    text({ name: `SB-02-SlotN-${idx}`, characters: slot.name, x: 14, y: 12, parent: card, props: { fontFamily: "Inter", fontSize: 13, fill: C2.text } });
    rect({
      name: `SB-02-SlotK-${idx}`,
      x: 234,
      y: 10,
      width: 70,
      height: 24,
      parent: card,
      props: { fill: C2.elevated, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 },
    });
    text({ name: `SB-02-SlotKT-${idx}`, characters: slot.key, x: 251, y: 16, parent: card, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
    text({ name: `SB-02-SlotF-${idx}`, characters: slot.file, x: 14, y: 34, parent: card, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });

    text({ name: `SB-02-SlotVL-${idx}`, characters: "Volume", x: 14, y: 56, parent: card, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
    text({ name: `SB-02-SlotVV-${idx}`, characters: `${slot.vol}%`, x: 274, y: 56, parent: card, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
    sliderBar(card, `SB-02-SlotVS-${idx}`, 14, 72, 282, slot.vol);

    rect({
      name: `SB-02-SlotPlay-${idx}`,
      x: 14,
      y: 100,
      width: 196,
      height: 28,
      parent: card,
      props: {
        fill: slot.playing ? C2.accentBg : C2.elevated,
        cornerRadius: 7,
        stroke: slot.playing ? C2.accent : C2.borderControl,
        strokeWeight: 1,
      },
    });
    text({
      name: `SB-02-SlotPlayT-${idx}`,
      characters: slot.playing ? "Playing..." : "Play",
      x: slot.playing ? 86 : 99,
      y: 108,
      parent: card,
      props: { fontFamily: "Inter", fontSize: 11, fill: slot.playing ? C2.accent : C2.text },
    });
    rect({
      name: `SB-02-SlotDel-${idx}`,
      x: 220,
      y: 100,
      width: 84,
      height: 28,
      parent: card,
      props: { fill: C2.surface, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 },
    });
    text({ name: `SB-02-SlotDelT-${idx}`, characters: "Delete", x: 244, y: 108, parent: card, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
  });
}

// =========================================================================
// SB-03-States (1280x800)
// =========================================================================
{
  const { main } = buildV24Shell("SB-03-States", 2720, "Soundboard", {
    tagLabel: "SOUNDBOARD v2.4 · STATES",
    vmicSidebarLabel: "Virtual Mic: Attention",
    vmicSidebarColor: C2.warn,
  });

  text({ name: "SB-03-Title", characters: "Soundboard States & Errors", x: 24, y: 12, parent: main, props: { fontFamily: "Playfair Display", fontSize: 32, fill: C2.text } });
  text({ name: "SB-03-Sub", characters: "Plain-language status badges, hotkey conflict feedback, silence notices, and file validation.", x: 24, y: 48, parent: main, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  // Top Card: Virtual Mic Card States (4 states)
  const vmStatesCard = bezelCard(main, "SB-03-VmStatesCard", 24, 72, 1028, 264);
  text({ name: "SB-03-VmStatesH", characters: "Virtual Mic Card States", x: 18, y: 10, parent: vmStatesCard, props: { fontFamily: "Playfair Display", fontSize: 20, fill: C2.text } });
  text({ name: "SB-03-VmStatesSub", characters: "Clear recovery guidance whenever VB-Cable, the microphone, or Windows speaker output needs attention.", x: 236, y: 16, parent: vmStatesCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  const vmStates = [
    {
      title: "Virtual Mic",
      badge: "VB-Cable not found",
      badgeW: 132,
      bg: C2.warnBg,
      col: C2.warn,
      desc: "Install VB-Audio Virtual Cable, then click Re-check so Discord and Valorant can use it.",
      action: "Download VB-Cable",
      x: 18,
      y: 44,
    },
    {
      title: "Virtual Mic",
      badge: "Microphone not found",
      badgeW: 146,
      bg: C2.warnBg,
      col: C2.warn,
      desc: "Your selected microphone was unplugged or disabled. Reconnect it or choose another mic.",
      action: "Pick microphone",
      x: 516,
      y: 44,
    },
    {
      title: "Virtual Mic",
      badge: "CABLE Input is set as your speakers",
      badgeW: 222,
      bg: C2.recBg,
      col: C2.recText,
      desc: "Virtual Mic stopped to prevent echo. Set Windows default playback back to your headphones.",
      action: "Re-check",
      x: 18,
      y: 148,
    },
    {
      title: "Virtual Mic",
      badge: "Error",
      badgeW: 54,
      bg: C2.recBg,
      col: C2.recText,
      desc: "Audio device disconnected unexpectedly. Retrying automatically in a few seconds.",
      action: "Retry now",
      x: 516,
      y: 148,
    },
  ];

  vmStates.forEach((st, idx) => {
    const box = createFrame({
      name: `SB-03-VmBox-${idx}`,
      x: st.x,
      y: st.y,
      width: 482,
      height: 92,
      parent: vmStatesCard,
      props: { fill: C2.sidebar, cornerRadius: 9, stroke: st.col, strokeWeight: 1 },
    });
    text({ name: `SB-03-VmT-${idx}`, characters: st.title, x: 14, y: 12, parent: box, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
    rect({ name: `SB-03-VmP-${idx}`, x: 92, y: 9, width: st.badgeW, height: 22, parent: box, props: { fill: st.bg, cornerRadius: 5, stroke: st.col, strokeWeight: 1 } });
    text({ name: `SB-03-VmPT-${idx}`, characters: st.badge, x: 102, y: 14, parent: box, props: { fontFamily: "Inter", fontSize: 10, fill: st.col } });
    text({ name: `SB-03-VmD-${idx}`, characters: st.desc, x: 14, y: 38, width: 326, parent: box, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });
    rect({ name: `SB-03-VmA-${idx}`, x: 350, y: 52, width: 118, height: 26, parent: box, props: { fill: C2.surface, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
    const actTextX = 350 + Math.max(10, Math.round((118 - st.action.length * 5.6) / 2));
    text({ name: `SB-03-VmAT-${idx}`, characters: st.action, x: actTextX, y: 59, parent: box, props: { fontFamily: "Inter", fontSize: 10, fill: C2.text } });
  });

  // Bottom Left Card: Hotkey Conflict & Shift-Only Guard
  const conflictCard = bezelCard(main, "SB-03-ConflictCard", 24, 348, 504, 334);
  text({ name: "SB-03-ConfH", characters: "Hotkey Conflicts & Rules", x: 18, y: 10, parent: conflictCard, props: { fontFamily: "Playfair Display", fontSize: 20, fill: C2.text } });

  const confSlot = createFrame({
    name: "SB-03-ConfSlot",
    x: 18,
    y: 44,
    width: 456,
    height: 142,
    parent: conflictCard,
    props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.recText, strokeWeight: 1 },
  });
  text({ name: "SB-03-CSName", characters: "Airhorn", x: 14, y: 12, parent: confSlot, props: { fontFamily: "Inter", fontSize: 13, fill: C2.text } });
  rect({ name: "SB-03-CSBadge", x: 74, y: 11, width: 68, height: 18, parent: confSlot, props: { fill: C2.recBg, cornerRadius: 4, stroke: C2.recText, strokeWeight: 1 } });
  text({ name: "SB-03-CSBadgeT", characters: "CONFLICT", x: 82, y: 14, parent: confSlot, props: { fontFamily: "Inter", fontSize: 9, fill: C2.recText } });
  rect({ name: "SB-03-CSKey", x: 368, y: 10, width: 74, height: 26, parent: confSlot, props: { fill: C2.recBg, cornerRadius: 6, stroke: C2.recText, strokeWeight: 1 } });
  text({ name: "SB-03-CSKeyT", characters: "Alt+C", x: 388, y: 17, parent: confSlot, props: { fontFamily: "Inter", fontSize: 11, fill: C2.recText } });
  text({ name: "SB-03-CSFile", characters: "airhorn.wav · 0:03", x: 14, y: 34, parent: confSlot, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  rect({ name: "SB-03-CSErr", x: 14, y: 58, width: 428, height: 34, parent: confSlot, props: { fill: C2.recBg, cornerRadius: 7, stroke: C2.recText, strokeWeight: 1 } });
  text({ name: "SB-03-CSErrT", characters: "Conflicts with Save replay", x: 26, y: 69, parent: confSlot, props: { fontFamily: "Inter", fontSize: 11, fill: C2.recText } });
  text({ name: "SB-03-CSNote", characters: "Previous binding is kept automatically until you pick an unused hotkey.", x: 14, y: 106, parent: confSlot, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });

  const shiftBox = createFrame({
    name: "SB-03-ShiftBox",
    x: 18,
    y: 198,
    width: 456,
    height: 110,
    parent: conflictCard,
    props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.warn, strokeWeight: 1 },
  });
  text({ name: "SB-03-ShLbl", characters: "Modifier required (Alt, Ctrl, or Win)", x: 14, y: 12, parent: shiftBox, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "SB-03-ShChip", x: 368, y: 10, width: 74, height: 24, parent: shiftBox, props: { fill: C2.warnBg, cornerRadius: 6, stroke: C2.warn, strokeWeight: 1 } });
  text({ name: "SB-03-ShChipT", characters: "Shift+1", x: 384, y: 16, parent: shiftBox, props: { fontFamily: "Inter", fontSize: 10, fill: C2.warn } });
  rect({ name: "SB-03-ShErr", x: 14, y: 44, width: 428, height: 50, parent: shiftBox, props: { fill: C2.warnBg, cornerRadius: 7, stroke: C2.warn, strokeWeight: 1 } });
  text({
    name: "SB-03-ShErrT",
    characters: "Add Alt, Ctrl or Win to this hotkey (Shift alone is used for walking in games).",
    x: 26,
    y: 54,
    width: 404,
    parent: shiftBox,
    props: { fontFamily: "Inter", fontSize: 11, fill: C2.warn },
  });

  // Bottom Right Card: Notices & File Errors
  const noticeCard = bezelCard(main, "SB-03-NoticeCard", 548, 348, 504, 334);
  text({ name: "SB-03-NotH", characters: "Notices & File Errors", x: 18, y: 10, parent: noticeCard, props: { fontFamily: "Playfair Display", fontSize: 20, fill: C2.text } });

  const offNotice = createFrame({
    name: "SB-03-OffNotice",
    x: 18,
    y: 44,
    width: 456,
    height: 82,
    parent: noticeCard,
    props: { fill: C2.warnBg, cornerRadius: 10, stroke: C2.warn, strokeWeight: 1 },
  });
  text({ name: "SB-03-OffK", characters: "VIRTUAL MIC OFF", x: 14, y: 10, parent: offNotice, props: { fontFamily: "Inter", fontSize: 9, fill: C2.warn, letterSpacing: 1 } });
  text({ name: "SB-03-OffT", characters: "Friends can't hear this — Virtual Mic is off", x: 14, y: 28, parent: offNotice, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  text({ name: "SB-03-OffSub", characters: "Hotkeys still play to your headphones while Virtual Mic is off.", x: 14, y: 50, parent: offNotice, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textSecondary } });

  const tooLongBox = createFrame({
    name: "SB-03-TooLong",
    x: 18,
    y: 138,
    width: 456,
    height: 82,
    parent: noticeCard,
    props: { fill: C2.recBg, cornerRadius: 10, stroke: C2.recText, strokeWeight: 1 },
  });
  text({ name: "SB-03-LongK", characters: "SOUND TOO LONG (MAX 15 SECONDS)", x: 14, y: 10, parent: tooLongBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.recText, letterSpacing: 1 } });
  text({
    name: "SB-03-LongT",
    characters: "This sound is longer than 15 seconds. Trim it first, then add it again.",
    x: 14,
    y: 30,
    width: 428,
    parent: tooLongBox,
    props: { fontFamily: "Inter", fontSize: 11, fill: C2.text },
  });

  const missingBox = createFrame({
    name: "SB-03-Missing",
    x: 18,
    y: 232,
    width: 456,
    height: 76,
    parent: noticeCard,
    props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.recText, strokeWeight: 1 },
  });
  text({ name: "SB-03-MissN", characters: "Victory Horn", x: 14, y: 12, parent: missingBox, props: { fontFamily: "Inter", fontSize: 12, fill: C2.text } });
  rect({ name: "SB-03-MissTag", x: 104, y: 11, width: 64, height: 18, parent: missingBox, props: { fill: C2.recBg, cornerRadius: 4, stroke: C2.recText, strokeWeight: 1 } });
  text({ name: "SB-03-MissTagT", characters: "MISSING", x: 114, y: 14, parent: missingBox, props: { fontFamily: "Inter", fontSize: 9, fill: C2.recText } });
  text({ name: "SB-03-MissT", characters: "Sound file is missing. Add it again.", x: 14, y: 40, parent: missingBox, props: { fontFamily: "Inter", fontSize: 11, fill: C2.recText } });
}

// =========================================================================
// SB-04 Trim (1280x800)
// =========================================================================
{
  const { root, main } = buildV24Shell("SB-04 Trim", 4080, "Soundboard", {
    tagLabel: "SOUNDBOARD v2.4 · TRIM",
    specText: "1920x1080 · 60 fps · 12 Mbps · Virtual Mic Running",
    vmicSidebarLabel: "Virtual Mic: Running",
    vmicSidebarColor: C2.ok,
    transportSub: "60 fps · 12 Mbps · Virtual Mic Running · 6 sounds",
  });

  // Underlying Soundboard view context (lightly dimmed behind modal)
  text({ name: "SB-04-Title", characters: "Soundboard", x: 24, y: 12, parent: main, props: { fontFamily: "Playfair Display", fontSize: 32, fill: C2.text } });
  text({ name: "SB-04-Sub", characters: "Press a slot hotkey in-game to play sounds to Discord, Valorant, and your headphones.", x: 24, y: 48, parent: main, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  const bgSlotsCard = bezelCard(main, "SB-04-BgSlots", 24, 80, 1028, 592);
  text({ name: "SB-04-BgSlotsH", characters: "Sound Slots", x: 18, y: 12, parent: bgSlotsCard, props: { fontFamily: "Playfair Display", fontSize: 20, fill: C2.text } });
  text({ name: "SB-04-BgSlotsMeta", characters: "6 sounds · 1.4 MB cached", x: 142, y: 18, parent: bgSlotsCard, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });

  const bgSlots = [
    { name: "Victory Theme", file: "victory_theme.mp3", dur: "0:03.2 / 2:41", key: "Alt+1", trimmed: true },
    { name: "Clutch Bell", file: "clutch_bell.mp3", dur: "0:02.1", key: "Alt+2", trimmed: false },
    { name: "Boss Intro", file: "boss_intro.flac", dur: "0:04.5 / 1:52", key: "Alt+3", trimmed: true },
  ];
  bgSlots.forEach((sl, idx) => {
    const sx = 18 + idx * 331;
    const card = createFrame({
      name: `SB-04-BgSlot-${idx}`,
      x: sx,
      y: 54,
      width: 318,
      height: 142,
      parent: bgSlotsCard,
      props: { fill: C2.sidebar, cornerRadius: 10, stroke: C2.divider, strokeWeight: 1 },
    });
    text({ name: `SB-04-BgSlotN-${idx}`, characters: sl.name, x: 14, y: 12, parent: card, props: { fontFamily: "Inter", fontSize: 13, fill: C2.text } });
    rect({ name: `SB-04-BgSlotK-${idx}`, x: 234, y: 10, width: 70, height: 24, parent: card, props: { fill: C2.elevated, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
    text({ name: `SB-04-BgSlotKT-${idx}`, characters: sl.key, x: 251, y: 16, parent: card, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
    text({ name: `SB-04-BgSlotF-${idx}`, characters: sl.file, x: 14, y: 34, parent: card, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
    rect({
      name: `SB-04-BgSlotDur-${idx}`,
      x: 132,
      y: 32,
      width: sl.trimmed ? 86 : 48,
      height: 18,
      parent: card,
      props: { fill: sl.trimmed ? C2.accentBg : C2.surface, cornerRadius: 4, stroke: sl.trimmed ? C2.accent : C2.divider, strokeWeight: 1 },
    });
    text({ name: `SB-04-BgSlotDurT-${idx}`, characters: sl.dur, x: 138, y: 36, parent: card, props: { fontFamily: "Inter", fontSize: 9, fill: sl.trimmed ? C2.accent : C2.textMuted } });
    rect({ name: `SB-04-BgSlotPlay-${idx}`, x: 14, y: 100, width: 120, height: 28, parent: card, props: { fill: C2.elevated, cornerRadius: 7, stroke: C2.borderControl, strokeWeight: 1 } });
    text({ name: `SB-04-BgSlotPlayT-${idx}`, characters: "Play", x: 60, y: 108, parent: card, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });
    rect({ name: `SB-04-BgSlotTrim-${idx}`, x: 142, y: 100, width: 76, height: 28, parent: card, props: { fill: sl.trimmed ? C2.accentBg : C2.surface, cornerRadius: 7, stroke: sl.trimmed ? C2.accent : C2.divider, strokeWeight: 1 } });
    text({ name: `SB-04-BgSlotTrimT-${idx}`, characters: "Trim", x: 168, y: 108, parent: card, props: { fontFamily: "Inter", fontSize: 11, fill: sl.trimmed ? C2.accent : C2.textSecondary } });
    rect({ name: `SB-04-BgSlotDel-${idx}`, x: 226, y: 100, width: 78, height: 28, parent: card, props: { fill: C2.surface, cornerRadius: 7, stroke: C2.divider, strokeWeight: 1 } });
    text({ name: `SB-04-BgSlotDelT-${idx}`, characters: "Delete", x: 247, y: 108, parent: card, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });
  });

  // Modal Backdrop Dimmer over full frame
  rect({
    name: "SB-04-Backdrop",
    x: 0,
    y: 38,
    width: 1280,
    height: 762,
    parent: root,
    props: { fill: "#0A0908", opacity: 0.78 },
  });

  // Centered Sound Trim Modal (700 x 436)
  const modal = bezelCard(root, "SB-04-TrimModal", 290, 176, 700, 436);

  // Modal Header
  rect({ name: "SB-04-HdrIcon", x: 20, y: 16, width: 32, height: 32, parent: modal, props: { fill: C2.accentBg, cornerRadius: 8, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "SB-04-HdrIconT", characters: "✂", x: 30, y: 24, parent: modal, props: { fontFamily: "Inter", fontSize: 13, fill: C2.accent } });
  text({ name: "SB-04-HdrTitle", characters: "Trim Sound · Victory Theme", x: 64, y: 14, parent: modal, props: { fontFamily: "Playfair Display", fontSize: 22, fill: C2.text } });
  text({ name: "SB-04-HdrSub", characters: "victory_theme.mp3 · Non-destructive trim with 5 ms edge fades", x: 64, y: 40, parent: modal, props: { fontFamily: "Inter", fontSize: 10, fill: C2.textMuted } });
  rect({ name: "SB-04-CloseBtn", x: 644, y: 16, width: 30, height: 30, parent: modal, props: { fill: C2.elevated, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "SB-04-CloseTxt", characters: "×", x: 655, y: 22, parent: modal, props: { fontFamily: "Inter", fontSize: 15, fill: C2.textSecondary } });
  rect({ name: "SB-04-HdrDiv", x: 0, y: 62, width: 692, height: 1, parent: modal, props: { fill: C2.divider } });

  // Timecode Readout Strip
  text({ name: "SB-04-TcStart", characters: "Start  00:42.100", x: 20, y: 78, parent: modal, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  rect({ name: "SB-04-TcSelPill", x: 206, y: 74, width: 158, height: 22, parent: modal, props: { fill: C2.accentBg, cornerRadius: 6, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "SB-04-TcSelTxt", characters: "Selected  00:03.200", x: 222, y: 79, parent: modal, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  text({ name: "SB-04-TcEnd", characters: "End  00:45.300", x: 422, y: 78, parent: modal, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  text({ name: "SB-04-TcTot", characters: "Total  02:41.000", x: 576, y: 78, parent: modal, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textMuted } });

  // Waveform Canvas Container (652 x 136)
  const wfBox = createFrame({
    name: "SB-04-WaveformBox",
    x: 20,
    y: 108,
    width: 652,
    height: 136,
    parent: modal,
    props: { fill: C2.bg, cornerRadius: 10, stroke: C2.borderControl, strokeWeight: 1, clip: true },
  });

  // Selection highlight region [170 .. 430]
  const selX = 170;
  const selW = 260;
  rect({ name: "SB-04-WfSelFill", x: selX, y: 0, width: selW, height: 136, parent: wfBox, props: { fill: C2.accent, opacity: 0.11 } });
  rect({ name: "SB-04-WfCenter", x: 0, y: 68, width: 652, height: 1, parent: wfBox, props: { fill: C2.divider } });

  // 52 deterministic peak bars across the 652px canvas
  const barCount = 52;
  for (let i = 0; i < barCount; i += 1) {
    const bx = 8 + i * 12.2;
    const t = i / barCount;
    const amp = Math.round(
      10 +
        48 *
          Math.abs(Math.sin(t * Math.PI)) *
          (0.42 + 0.58 * Math.abs(Math.sin(t * 17.5 + 0.6) * Math.cos(t * 7.2))),
    );
    const inSel = bx >= selX && bx <= selX + selW;
    rect({
      name: `SB-04-Bar-${i}`,
      x: Math.round(bx),
      y: 68 - amp,
      width: 6,
      height: amp * 2,
      parent: wfBox,
      props: { fill: inSel ? C2.accent : "#443C36", cornerRadius: 2 },
    });
  }

  // Dimmed overlays outside selection
  rect({ name: "SB-04-DimL", x: 0, y: 0, width: selX, height: 136, parent: wfBox, props: { fill: C2.bg, opacity: 0.52 } });
  rect({ name: "SB-04-DimR", x: selX + selW, y: 0, width: 652 - (selX + selW), height: 136, parent: wfBox, props: { fill: C2.bg, opacity: 0.52 } });

  // Top & Bottom active selection rails
  rect({ name: "SB-04-RailTop", x: selX, y: 0, width: selW, height: 2, parent: wfBox, props: { fill: C2.accent } });
  rect({ name: "SB-04-RailBot", x: selX, y: 134, width: selW, height: 2, parent: wfBox, props: { fill: C2.accent } });

  // Preview Playhead
  rect({ name: "SB-04-Playhead", x: 266, y: 0, width: 2, height: 136, parent: wfBox, props: { fill: C2.text } });

  // Start Handle
  rect({ name: "SB-04-HandleLineL", x: selX - 1, y: 0, width: 2, height: 136, parent: wfBox, props: { fill: C2.accent } });
  rect({ name: "SB-04-HandlePillL", x: selX - 6, y: 52, width: 12, height: 32, parent: wfBox, props: { fill: C2.accent, cornerRadius: 4, stroke: C2.bg, strokeWeight: 1 } });

  // End Handle
  rect({ name: "SB-04-HandleLineR", x: selX + selW - 1, y: 0, width: 2, height: 136, parent: wfBox, props: { fill: C2.accent } });
  rect({ name: "SB-04-HandlePillR", x: selX + selW - 6, y: 52, width: 12, height: 32, parent: wfBox, props: { fill: C2.accent, cornerRadius: 4, stroke: C2.bg, strokeWeight: 1 } });

  // Numeric Start & End Input Boxes
  const inStart = createFrame({
    name: "SB-04-InputStart",
    x: 20,
    y: 260,
    width: 318,
    height: 70,
    parent: modal,
    props: { fill: C2.sidebar, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: "SB-04-InStartLbl", characters: "START (SECONDS)", x: 12, y: 9, parent: inStart, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1 } });
  text({ name: "SB-04-InStartTc", characters: "00:42.100", x: 244, y: 9, parent: inStart, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  rect({ name: "SB-04-InStartField", x: 12, y: 30, width: 294, height: 28, parent: inStart, props: { fill: C2.bg, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "SB-04-InStartVal", characters: "42.100", x: 22, y: 38, parent: inStart, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });

  const inEnd = createFrame({
    name: "SB-04-InputEnd",
    x: 354,
    y: 260,
    width: 318,
    height: 70,
    parent: modal,
    props: { fill: C2.sidebar, cornerRadius: 8, stroke: C2.divider, strokeWeight: 1 },
  });
  text({ name: "SB-04-InEndLbl", characters: "END (SECONDS)", x: 12, y: 9, parent: inEnd, props: { fontFamily: "Inter", fontSize: 9, fill: C2.textMuted, letterSpacing: 1 } });
  text({ name: "SB-04-InEndTc", characters: "00:45.300", x: 244, y: 9, parent: inEnd, props: { fontFamily: "Inter", fontSize: 10, fill: C2.accent } });
  rect({ name: "SB-04-InEndField", x: 12, y: 30, width: 294, height: 28, parent: inEnd, props: { fill: C2.bg, cornerRadius: 6, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "SB-04-InEndVal", characters: "45.300", x: 22, y: 38, parent: inEnd, props: { fontFamily: "Inter", fontSize: 11, fill: C2.text } });

  // Footer Action Bar
  rect({ name: "SB-04-FootDiv", x: 20, y: 352, width: 652, height: 1, parent: modal, props: { fill: C2.divider } });
  rect({ name: "SB-04-PrevBtn", x: 20, y: 370, width: 132, height: 34, parent: modal, props: { fill: C2.accentBg, cornerRadius: 8, stroke: C2.accent, strokeWeight: 1 } });
  text({ name: "SB-04-PrevTxt", characters: "▶ Preview   Space", x: 36, y: 381, parent: modal, props: { fontFamily: "Inter", fontSize: 11, fill: C2.accent } });
  rect({ name: "SB-04-ResetBtn", x: 162, y: 370, width: 82, height: 34, parent: modal, props: { fill: C2.surface, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "SB-04-ResetTxt", characters: "Reset", x: 187, y: 381, parent: modal, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });

  rect({ name: "SB-04-CancelBtn", x: 498, y: 370, width: 82, height: 34, parent: modal, props: { fill: C2.surface, cornerRadius: 8, stroke: C2.borderControl, strokeWeight: 1 } });
  text({ name: "SB-04-CancelTxt", characters: "Cancel", x: 520, y: 381, parent: modal, props: { fontFamily: "Inter", fontSize: 11, fill: C2.textSecondary } });
  rect({ name: "SB-04-SaveBtn", x: 590, y: 370, width: 82, height: 34, parent: modal, props: { fill: C2.accent, cornerRadius: 17 } });
  text({ name: "SB-04-SaveTxt", characters: "Save", x: 618, y: 381, parent: modal, props: { fontFamily: "Inter", fontSize: 11, fill: C2.bg } });
}

// =========================================================================
// SB-05 macOS setup (1280x800)
// =========================================================================
buildSetupFrame("SB-05", "SB-05 macOS setup", 5440, {
  tag: "SOUNDBOARD · macOS SETUP",
  sub: "Play sounds to Discord, other voice apps, and your headphones. Zero CPU or RAM when off.",
  install: "Download and install the free driver, then restart your Mac if VB-Cable is not detected.",
  discord: 'Discord: Input Device = "VB-Cable"',
  game: 'Games and other voice apps: Microphone = "VB-Cable"',
  stopAll: { label: "Option+0", x: 772 },
  empty: "Add or drop WAV, MP3, OGG, or FLAC sounds and pick a hotkey with Option, Ctrl, or Cmd.",
});

const outPath = path.join(__dirname, "kage_commands.json");
fs.writeFileSync(outPath, JSON.stringify(cmds, null, 2));
console.log(`Wrote ${cmds.length} FigCraft commands (lastId=${nextId - 1}) to ${outPath}`);
