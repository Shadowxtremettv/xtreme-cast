// Renders the Xtreme Cast icon (xtreme-cast.svg) with headless Edge into every size the app needs:
//   png/xtreme-cast-<n>.png          the desktop sizes (window icon, Dioxus bundle)
//   xtreme-cast.ico                  the exe's icon (16-256, PNG entries)
//   android/mipmap-*/ic_launcher*.png and ic_launcher_foreground/background (adaptive icon), copied in by android-patch.ps1
// Usage: node assets/icon/render-icons.mjs        (no network; Edge + this folder only)
import fs from "fs";
import path from "path";
import { spawn } from "child_process";
import { fileURLToPath } from "url";

const DIR = path.dirname(fileURLToPath(import.meta.url));
const svg = fs.readFileSync(path.join(DIR, "xtreme-cast.svg"), "utf8");
const EDGE = "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";
const PORT = 9461;
const prof = fs.mkdtempSync(path.join(process.env.TEMP || DIR, "xc-icon-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const edge = spawn(EDGE, ["--headless=new", `--remote-debugging-port=${PORT}`, "--hide-scrollbars", "--force-device-scale-factor=1", `--user-data-dir=${prof}`, "about:blank"], { stdio: "ignore" });
let ws;
for (let i = 0; i < 40 && !ws; i++) { await sleep(400); try { const p = (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).find((t) => t.type === "page"); if (p) ws = new WebSocket(p.webSocketDebuggerUrl); } catch {} }
await new Promise((r) => (ws.onopen = r));
let n = 0; const wait = new Map();
ws.onmessage = (m) => { const d = JSON.parse(m.data); if (wait.has(d.id)) { if (d.error) console.error(d.error); wait.get(d.id)(d.result); wait.delete(d.id); } };
const cdp = (method, params = {}) => new Promise((r) => { const id = ++n; wait.set(id, r); ws.send(JSON.stringify({ id, method, params })); });
await cdp("Page.enable");
await cdp("Emulation.setDefaultBackgroundColorOverride", { color: { r: 0, g: 0, b: 0, a: 0 } });

// One picture of `size` px. `body` is the SVG to draw (defaults to the whole icon).
async function render(size, body = svg) {
  await cdp("Emulation.setDeviceMetricsOverride", { width: size, height: size, deviceScaleFactor: 1, mobile: false });
  const html = `<!doctype html><html><head><style>html,body{margin:0;background:transparent}svg{display:block;width:${size}px;height:${size}px}</style></head><body>${body}</body></html>`;
  await cdp("Page.navigate", { url: "data:text/html;base64," + Buffer.from(html).toString("base64") });
  await sleep(250);
  for (let tries = 0; ; tries++) {
    const r = await cdp("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: size, height: size, scale: 1 } });
    if (r && r.data) return Buffer.from(r.data, "base64");
    if (tries > 10) throw new Error("Edge gave no picture at " + size + " px");
    await sleep(300);
  }
}
const out = (rel, buf) => { const f = path.join(DIR, rel); fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, buf); };

// Desktop PNGs + the .ico
const pngs = {};
for (const s of [16, 20, 24, 32, 40, 48, 64, 96, 128, 256, 512, 1024]) { pngs[s] = await render(s); out(`png/xtreme-cast-${s}.png`, pngs[s]); }
const icoSizes = [16, 20, 24, 32, 40, 48, 64, 256];
const head = Buffer.alloc(6 + 16 * icoSizes.length);
head.writeUInt16LE(0, 0); head.writeUInt16LE(1, 2); head.writeUInt16LE(icoSizes.length, 4);
let offset = head.length;
icoSizes.forEach((s, i) => {
  const e = 6 + 16 * i, data = pngs[s];
  head.writeUInt8(s >= 256 ? 0 : s, e); head.writeUInt8(s >= 256 ? 0 : s, e + 1);
  head.writeUInt8(0, e + 2); head.writeUInt8(0, e + 3);
  head.writeUInt16LE(1, e + 4); head.writeUInt16LE(32, e + 6);
  head.writeUInt32LE(data.length, e + 8); head.writeUInt32LE(offset, e + 12);
  offset += data.length;
});
out("xtreme-cast.ico", Buffer.concat([head, ...icoSizes.map((s) => pngs[s])]));

// Android. Legacy launcher = the whole tile; adaptive icon = the tile's background + the mark, scaled so the mark
// sits inside the 66/108 safe zone that every launcher mask (circle, squircle, teardrop) keeps.
const inner = svg.replace(/^[\s\S]*?<svg[^>]*>/, "").replace(/<\/svg>\s*$/, "");
const defs = inner.match(/<defs>[\s\S]*?<\/defs>/)[0];
const markOnly = inner.slice(inner.indexOf("<!-- mark -->"));
const background = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">${defs}<rect width="1024" height="1024" fill="url(#tile)"/><rect width="1024" height="1024" fill="url(#glow)"/></svg>`;
// the smallest circle around the mark (after its translate) is centred at (498,514) with radius 524: fit it into the 66/108 safe zone
const k = (512 * 66 / 108) / 524;
const foreground = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">${defs}<g transform="translate(512 512) scale(${k.toFixed(4)}) translate(-498 -514)">${markOnly}</g></svg>`;
const dens = { mdpi: 1, hdpi: 1.5, xhdpi: 2, xxhdpi: 3, xxxhdpi: 4 };
for (const [d, m] of Object.entries(dens)) {
  const legacy = await render(Math.round(48 * m));
  out(`android/mipmap-${d}/ic_launcher.png`, legacy);
  out(`android/mipmap-${d}/ic_launcher_round.png`, legacy);
  out(`android/mipmap-${d}/ic_launcher_foreground.png`, await render(Math.round(108 * m), foreground));
  out(`android/mipmap-${d}/ic_launcher_background.png`, await render(Math.round(108 * m), background));
}
out("android/mipmap-anydpi-v26/ic_launcher.xml", `<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@mipmap/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />
</adaptive-icon>
`);
fs.copyFileSync(path.join(DIR, "android/mipmap-anydpi-v26/ic_launcher.xml"), path.join(DIR, "android/mipmap-anydpi-v26/ic_launcher_round.xml"));
// a preview of the adaptive icon under a circle mask, for checking the safe zone
out("preview-android-round.png", await render(432, `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><defs><clipPath id="c"><circle cx="512" cy="512" r="${512 * 72 / 108}"/></clipPath></defs><g clip-path="url(#c)">${background.replace(/^<svg[^>]*>|<\/svg>$/g, "")}<g>${foreground.replace(/^<svg[^>]*>|<\/svg>$/g, "")}</g></g></svg>`));

// Close the real browser: Edge's packaged launcher hands over to it and exits, so killing the launcher left it running.
try {
  const v = await (await fetch(`http://127.0.0.1:${PORT}/json/version`)).json();
  const b = new WebSocket(v.webSocketDebuggerUrl);
  await new Promise((r) => (b.onopen = r));
  b.send(JSON.stringify({ id: 1, method: "Browser.close" }));
  await sleep(800);
} catch {}
ws.close(); edge.kill();
await sleep(500);
try { fs.rmSync(prof, { recursive: true, force: true }); } catch {}
console.log("rendered:", Object.keys(pngs).join(", "), "+ xtreme-cast.ico + android mipmaps");
process.exit(0);
