// Xtreme Cast Studio for Stream Deck. Talks to the app on this computer only (http://127.0.0.1:47820).
// Setup is one click: the first time, the plugin asks Xtreme Cast to connect and you press Allow there.
// "Switch scene" keys fill themselves in: the first one is your first scene, the next your second, and so
// on (left to right, top to bottom), named after the scene. Pick a specific scene in a key's settings if you like.
const API = "http://127.0.0.1:47820/api/";
let ws = null, uuid = "", token = "", pairing = false, asked = false;   // asked: tried once; ask again only on a key press
const keys = {};          // context -> { action, settings, coords, on, title }
let lastState = null;

function send(o) { if (ws && ws.readyState === 1) ws.send(JSON.stringify(o)); }
const saveToken = (t) => { token = t; send({ event: "setGlobalSettings", context: uuid, payload: { token: t } }); };

async function call(path) {
  if (!token) throw new Error("nocode");
  const r = await fetch(API + path + (path.includes("?") ? "&" : "?") + "token=" + encodeURIComponent(token), { cache: "no-store" });
  if (r.status === 401) { token = ""; throw new Error("code"); }
  if (!r.ok) throw new Error("http");
  return r.json();
}

// One-click pairing: ask the app, then wait (up to 2 minutes) for Allow.
async function pair(force) {
  if (pairing || (asked && !force)) return;
  pairing = true; asked = true;
  try {
    const r = await fetch(API + "pair/start", { cache: "no-store" });
    if (!r.ok) throw new Error("no app");
    const { id } = await r.json();
    for (let i = 0; i < 80 && pairing; i++) {
      await new Promise((ok) => setTimeout(ok, 1500));
      const s = await (await fetch(API + "pair/status?id=" + id, { cache: "no-store" })).json().catch(() => ({}));
      if (s.token) { saveToken(s.token); break; }
      if (s.denied || s.error) break;
    }
  } catch (e) {}
  pairing = false;
}

// Which scene a key shows: the one picked in its settings, or the next in order (by key position).
function sceneFor(ctx, st) {
  const k = keys[ctx];
  if (k.settings && k.settings.scene) return { name: k.settings.scene, index: st ? st.scenes.findIndex((n) => n.toLowerCase() === k.settings.scene.toLowerCase()) : -1 };
  const auto = Object.entries(keys).filter(([, v]) => v.action === "com.xtremecast.studio.scene" && !(v.settings && v.settings.scene))
    .sort(([, a], [, b]) => (a.coords.row - b.coords.row) || (a.coords.column - b.coords.column));
  const slot = auto.findIndex(([c]) => c === ctx);
  return { name: st && st.scenes[slot] ? st.scenes[slot] : "", index: st && st.scenes[slot] ? slot : -1 };
}

function paint() {
  const st = lastState;
  for (const [ctx, k] of Object.entries(keys)) {
    if (k.action !== "com.xtremecast.studio.scene") continue;
    let on = false, title;
    if (!token) title = pairing ? "Allow in\nXtreme Cast" : (asked ? "Press to\nconnect" : "Open\nXtreme Cast");
    else if (!st) title = "Open\nXtreme Cast";
    else { const s = sceneFor(ctx, st); on = s.index >= 0 && s.index + 1 === st.program; title = s.name || "No scene"; }
    if (k.on !== on) { k.on = on; send({ event: "setState", context: ctx, payload: { state: on ? 1 : 0 } }); }
    if (k.title !== title) { k.title = title; send({ event: "setTitle", context: ctx, payload: { title, target: 0 } }); }
  }
}

async function poll() {
  if (!token) { lastState = null; paint(); pair(); return; }
  try { lastState = await call("state"); } catch (e) { lastState = null; if (!token) pair(); }
  paint();
}

async function press(ctx) {
  const k = keys[ctx]; if (!k) return;
  if (!token) { pair(true); send({ event: "showAlert", context: ctx }); return; }
  let path = "";
  if (k.action === "com.xtremecast.studio.scene") {
    const s = sceneFor(ctx, lastState);
    if (s.index < 0) { send({ event: "showAlert", context: ctx }); return; }
    path = "do?cmd=scene&index=" + (s.index + 1);
  }
  else if (k.action === "com.xtremecast.studio.next") path = "do?cmd=next";
  else if (k.action === "com.xtremecast.studio.prev") path = "do?cmd=prev";
  else if (k.action === "com.xtremecast.studio.transition") path = "do?cmd=transition";
  try { await call(path); setTimeout(poll, 150); }
  catch (e) { send({ event: "showAlert", context: ctx }); }
}

// Stream Deck calls this to connect the plugin.
function connectElgatoStreamDeckSocket(port, pluginUUID, registerEvent) {
  uuid = pluginUUID;
  ws = new WebSocket("ws://127.0.0.1:" + port);
  ws.onopen = () => { send({ event: registerEvent, uuid }); send({ event: "getGlobalSettings", context: uuid }); setInterval(() => { if (Object.keys(keys).length) poll(); }, 1000); };
  ws.onmessage = (m) => {
    let d; try { d = JSON.parse(m.data); } catch (e) { return; }
    const ctx = d.context;
    switch (d.event) {
      case "willAppear": keys[ctx] = { action: d.action, settings: (d.payload && d.payload.settings) || {}, coords: (d.payload && d.payload.coordinates) || { row: 99, column: 99 } }; for (const k of Object.values(keys)) k.title = null; poll(); break;
      case "willDisappear": delete keys[ctx]; for (const k of Object.values(keys)) k.title = null; paint(); break;
      case "didReceiveSettings": if (keys[ctx]) { keys[ctx].settings = d.payload.settings || {}; for (const k of Object.values(keys)) k.title = null; paint(); } break;
      case "didReceiveGlobalSettings": token = String((d.payload.settings || {}).token || "").trim().toUpperCase(); poll(); break;
      case "keyDown": press(ctx); break;
    }
  };
}
