// Xtreme Cast editor: capture cards and webcams drawn by the window itself, the way a browser shows a webcam
// (the graphics card draws the picture; no FFmpeg, no JPEGs). Each device is opened once and shared by every
// <video data-cam="name"> that shows it, on both canvases. Before going live or recording the window lets go of
// them (only one program at a time can have a capture card, and the stream's FFmpeg needs it), and takes them back
// after. A device that's busy in another app or unplugged says so on the canvas and comes back by itself.
(() => {
  if (window.__xc) return;
  const xc = window.__xc = { on: true, test: "", streams: new Map(), opening: new Map(), errors: new Map(), keep: [] };
  // "Elgato 4K X (0fd9:009b)" (how the browser names a USB device) → "elgato 4k x".
  const norm = (s) => (s || "").toLowerCase().replace(/\s*\([0-9a-f]{4}:[0-9a-f]{4}\)\s*$/i, "").replace(/[^a-z0-9]+/g, " ").trim();
  async function devices() {
    let list = (await navigator.mediaDevices.enumerateDevices().catch(() => [])).filter((d) => d.kind === "videoinput");
    // Device names show only once camera access was given; the app allows it, so ask once and look again.
    if (list.length && list.every((d) => !d.label)) {
      try { const s = await navigator.mediaDevices.getUserMedia({ video: true }); s.getTracks().forEach((t) => t.stop()); } catch (e) {}
      list = (await navigator.mediaDevices.enumerateDevices().catch(() => [])).filter((d) => d.kind === "videoinput");
    }
    return list;
  }
  function pick(list, name) {
    if (xc.test && name === xc.test) return list[0];
    const n = norm(name);
    return list.find((d) => norm(d.label) === n)
      || list.find((d) => { const l = norm(d.label); return l && (l.startsWith(n) || n.startsWith(l)); })
      || list.find((d) => { const l = norm(d.label); return l && (l.includes(n) || n.includes(l)); });
  }
  function words(name, e) {
    // The browser's own errors by name (NotReadableError…); this file's by message ("notfound", "off").
    const why = (e && e.name && e.name !== "Error" ? e.name : e && e.message) || String(e);
    if (why === "notfound" || why === "NotFoundError") return `${name} isn't connected. Plug it in and it shows here by itself.`;
    if (why === "NotReadableError" || why === "AbortError" || why === "TrackStartError") return `${name} is in use by another app (OBS, the 4K Capture Utility, Camera Hub…). Close it there and it shows here by itself.`;
    if (why === "off") return "";
    return `${name} couldn't be opened (${why}). It's tried again by itself.`;
  }
  // Opens a device (once; later callers get the same stream).
  xc.open = (name, w, h, fps) => {
    if (xc.streams.has(name)) return Promise.resolve(xc.streams.get(name));
    if (xc.opening.has(name)) return xc.opening.get(name);
    const p = (async () => {
      const d = pick(await devices(), name);
      if (!d) throw new Error("notfound");
      const want = { deviceId: { exact: d.deviceId }, width: { ideal: w || 1920 }, height: { ideal: h || 1080 }, frameRate: { ideal: fps || 60 } };
      let s;
      try { s = await navigator.mediaDevices.getUserMedia({ audio: false, video: want }); }
      catch (e) { if (e && e.name === "OverconstrainedError") s = await navigator.mediaDevices.getUserMedia({ audio: false, video: { deviceId: { exact: d.deviceId } } }); else throw e; }
      if (!xc.on) { s.getTracks().forEach((t) => t.stop()); throw new Error("off"); }
      // Unplugged while showing: forget it, so the next look opens it again.
      s.getVideoTracks().forEach((t) => t.addEventListener("ended", () => { if (xc.streams.get(name) === s) xc.streams.delete(name); later(); }));
      xc.streams.set(name, s);
      xc.errors.delete(name);
      return s;
    })().catch((e) => { xc.errors.set(name, words(name, e)); throw e; }).finally(() => xc.opening.delete(name));
    xc.opening.set(name, p);
    return p;
  };
  function note(v, text) {
    const box = v.parentElement;
    if (!box) return;
    if (text) box.setAttribute("data-msg", text); else box.removeAttribute("data-msg");
  }
  // Every video[data-cam] shows its device's stream.
  function attach() {
    if (!xc.on) return;
    for (const v of document.querySelectorAll("video[data-cam]")) {
      const name = v.dataset.cam;
      const s = xc.streams.get(name);
      if (s) {
        if (v.srcObject !== s) { v.srcObject = s; v.play().catch(() => {}); }
        note(v, "");
        continue;
      }
      if (xc.errors.has(name)) note(v, xc.errors.get(name));
      if (!xc.opening.has(name)) xc.open(name, +v.dataset.w, +v.dataset.h, +v.dataset.fps).then(later, () => later());
    }
    // Devices used anywhere in the collection stay open (scene switches are instant, like OBS).
    for (const k of xc.keep) if (!xc.streams.has(k.name) && !xc.opening.has(k.name) && !xc.errors.has(k.name)) xc.open(k.name, k.w, k.h, k.fps).catch(() => {});
  }
  let queued = false;
  function later() { if (queued) return; queued = true; requestAnimationFrame(() => { queued = false; attach(); }); }
  // Lets go of every device (before going live / recording). Resolves once they're closed.
  xc.release = async () => {
    xc.on = false;
    for (const s of xc.streams.values()) s.getTracks().forEach((t) => t.stop());
    xc.streams.clear();
    xc.errors.clear();
    for (const v of document.querySelectorAll("video[data-cam]")) v.srcObject = null;
    await Promise.allSettled([...xc.opening.values()]);
    await new Promise((r) => setTimeout(r, 300));
    return 1;
  };
  xc.resume = () => { if (!xc.on) { xc.on = true; xc.errors.clear(); } later(); return 1; };
  // The collection's devices: [{name, w, h, fps}]. Ones no longer used close.
  xc.setKeep = (list) => {
    xc.keep = list;
    for (const [k, s] of xc.streams) if (!list.some((x) => x.name === k) && !document.querySelector(`video[data-cam="${CSS.escape(k)}"]`)) { s.getTracks().forEach((t) => t.stop()); xc.streams.delete(k); }
    later();
    return 1;
  };
  new MutationObserver(later).observe(document.documentElement, { subtree: true, childList: true, attributes: true, attributeFilter: ["data-cam"] });
  // A device that was busy or unplugged: looked at again every 3 seconds (no programs started, nothing heavy).
  setInterval(() => { if (xc.on && xc.errors.size) { xc.errors.clear(); later(); } }, 3000);
  later();
})();
