// Region capture over a frozen frame of the monitor.
// - Select tool: hover highlights the window/control under the cursor; click saves it,
//   drag saves any area. A magnifier shows pixels and coordinates.
// - Drawing tools (toolbar at the top): draw on the frozen screen first, then select
//   the area; the drawings are baked into the saved image.
// Geometry is kept in image pixels (physical) and only scaled when drawing on screen.
const { invoke } = window.__TAURI__.core;

const $ = (id) => document.getElementById(id);
const frame = $("frame"), ink = $("ink"), live = $("live");
const sel = $("sel"), label = $("label"), hint = $("hint"), toolbar = $("toolbar");
const loupe = $("loupe"), zoom = $("zoom"), coords = $("coords"), textbox = $("textbox");

const DRAG_THRESHOLD = 4;   // image px of movement before a press becomes a drag
const ZOOM = 8;             // magnifier zoom factor
const LOUPE_CSS = 132;      // magnifier size in CSS px
const SIZE_NAMES = ["small", "medium", "large"];

let info = null;            // { width, height, windows, selftest, selftest_mode }
let k = 1;                  // size multiplier so strokes look the same on 1080p and 4K
let tool = "select";
let color = "#ef4444";
let sizeIdx = 1;
let anns = [];              // finished annotations, in drawing order
let redoStack = [];
let drawing = null;         // annotation being drawn right now
let press = null;           // select tool: where the mouse went down
let dragging = false;
let hovered = null;
let textAt = null;          // image-px position of the open text box
let done = false;

const sx = () => info.width / window.innerWidth;   // CSS px -> image px
const sy = () => info.height / window.innerHeight;
const toImage = (e) => ({ x: Math.round(e.clientX * sx()), y: Math.round(e.clientY * sy()) });
const contains = (r, p) => p.x >= r.x && p.y >= r.y && p.x < r.x + r.w && p.y < r.y + r.h;
const area = (r) => r.w * r.h;
const fullRect = () => ({ x: 0, y: 0, w: info.width, h: info.height });

function norm(a) {
  const x = Math.min(a.x1, a.x2), y = Math.min(a.y1, a.y2);
  return { x, y, w: Math.abs(a.x2 - a.x1), h: Math.abs(a.y2 - a.y1) };
}
const stroke = (a) => [3, 5, 9][a.size] * k;
const fontPx = (a) => [22, 32, 48][a.size] * k;
const stepR = (a) => [14, 18, 26][a.size] * k;
const blurPx = (a) => [6, 10, 16][a.size] * k;
const pixelPx = (a) => [8, 14, 22][a.size] * k;

// ---------- drawing annotations (shared by screen and saved image) ----------
// `f` = output pixels per image pixel: needed for blur, whose radius ignores the transform.
function render(ctx, a, f) {
  ctx.save();
  ctx.strokeStyle = ctx.fillStyle = a.color;
  ctx.lineWidth = stroke(a);
  ctx.lineCap = ctx.lineJoin = "round";
  const r = norm(a);
  switch (a.type) {
    case "rect":
      ctx.strokeRect(r.x, r.y, r.w, r.h);
      break;
    case "ellipse":
      ctx.beginPath();
      ctx.ellipse(r.x + r.w / 2, r.y + r.h / 2, r.w / 2, r.h / 2, 0, 0, Math.PI * 2);
      ctx.stroke();
      break;
    case "line":
      ctx.beginPath(); ctx.moveTo(a.x1, a.y1); ctx.lineTo(a.x2, a.y2); ctx.stroke();
      break;
    case "arrow": {
      const ang = Math.atan2(a.y2 - a.y1, a.x2 - a.x1);
      const head = stroke(a) * 3.2 + 8 * k;
      ctx.beginPath();
      ctx.moveTo(a.x1, a.y1);
      ctx.lineTo(a.x2 - Math.cos(ang) * head * 0.6, a.y2 - Math.sin(ang) * head * 0.6);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(a.x2, a.y2);
      ctx.lineTo(a.x2 - head * Math.cos(ang - 0.45), a.y2 - head * Math.sin(ang - 0.45));
      ctx.lineTo(a.x2 - head * Math.cos(ang + 0.45), a.y2 - head * Math.sin(ang + 0.45));
      ctx.closePath();
      ctx.fill();
      break;
    }
    case "pen":
      ctx.beginPath();
      a.points.forEach((p, i) => (i ? ctx.lineTo(p.x, p.y) : ctx.moveTo(p.x, p.y)));
      ctx.stroke();
      break;
    case "highlight":
      ctx.globalAlpha = 0.35;
      ctx.fillRect(r.x, r.y, r.w, r.h);
      break;
    case "text": {
      ctx.font = `600 ${fontPx(a)}px "Segoe UI", system-ui, sans-serif`;
      ctx.textBaseline = "top";
      ctx.lineWidth = Math.max(2, fontPx(a) / 7);
      ctx.strokeStyle = a.color === "#111111" ? "rgba(255,255,255,0.85)" : "rgba(0,0,0,0.7)";
      ctx.strokeText(a.text, a.x1, a.y1);
      ctx.fillText(a.text, a.x1, a.y1);
      break;
    }
    case "step": {
      const rad = stepR(a);
      ctx.beginPath(); ctx.arc(a.x1, a.y1, rad, 0, Math.PI * 2); ctx.fill();
      ctx.lineWidth = Math.max(2, rad / 7); ctx.strokeStyle = "#fff"; ctx.stroke();
      ctx.fillStyle = a.color === "#ffffff" || a.color === "#facc15" ? "#111" : "#fff";
      ctx.font = `700 ${rad * 1.15}px "Segoe UI", system-ui, sans-serif`;
      ctx.textAlign = "center"; ctx.textBaseline = "middle";
      ctx.fillText(String(a.n), a.x1, a.y1 + rad * 0.06);
      break;
    }
    case "blur": {
      ctx.beginPath(); ctx.rect(r.x, r.y, r.w, r.h); ctx.clip();
      const b = blurPx(a), pad = b * 2;
      ctx.filter = `blur(${b * f}px)`;
      ctx.drawImage(frame, r.x - pad, r.y - pad, r.w + pad * 2, r.h + pad * 2, r.x - pad, r.y - pad, r.w + pad * 2, r.h + pad * 2);
      break;
    }
    case "pixelate": {
      const b = pixelPx(a);
      const tw = Math.max(1, Math.ceil(r.w / b)), th = Math.max(1, Math.ceil(r.h / b));
      const tmp = document.createElement("canvas");
      tmp.width = tw; tmp.height = th;
      tmp.getContext("2d").drawImage(frame, r.x, r.y, tw * b, th * b, 0, 0, tw, th);
      ctx.beginPath(); ctx.rect(r.x, r.y, r.w, r.h); ctx.clip();
      ctx.imageSmoothingEnabled = false;
      ctx.drawImage(tmp, 0, 0, tw, th, r.x, r.y, tw * b, th * b);
      break;
    }
    case "testfill": // self-test only: solid block with a known colour
      ctx.fillRect(r.x, r.y, r.w, r.h);
      break;
  }
  ctx.restore();
}

// Blur/pixelate are drawn as a dashed box while dragging (cheap); the real effect on release.
function renderPreview(ctx, a, f) {
  if (a.type !== "blur" && a.type !== "pixelate") return render(ctx, a, f);
  const r = norm(a);
  ctx.save();
  ctx.setLineDash([6 * k, 5 * k]);
  ctx.lineWidth = 2 * k;
  ctx.strokeStyle = "#fff";
  ctx.strokeRect(r.x, r.y, r.w, r.h);
  ctx.restore();
}

function screenScale(c) {
  const f = c.width / info.width;
  const ctx = c.getContext("2d");
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, c.width, c.height);
  ctx.setTransform(f, 0, 0, f, 0, 0);
  return { ctx, f };
}

function redrawInk() {
  const { ctx, f } = screenScale(ink);
  for (const a of anns) render(ctx, a, f);
}

function redrawLive() {
  const { ctx, f } = screenScale(live);
  if (drawing) renderPreview(ctx, drawing, f);
}

// ---------- select tool: hover highlight, selection box, magnifier ----------
function hitTest(p) {
  for (const win of info.windows) {
    if (!contains(win.rect, p)) continue;
    let best = null;
    for (const c of win.children) {
      if (contains(c, p) && (!best || area(c) < area(best))) best = c;
    }
    return best ? { rect: best, title: win.title } : { rect: win.rect, title: win.title };
  }
  return { rect: fullRect(), title: "Full screen" };
}

function rectBetween(a, b) {
  const x = Math.min(a.x, b.x), y = Math.min(a.y, b.y);
  return { x, y, w: Math.abs(a.x - b.x), h: Math.abs(a.y - b.y) };
}

function drawBox(r, text, isDrag) {
  const css = { x: r.x / sx(), y: r.y / sy(), w: r.w / sx(), h: r.h / sy() };
  Object.assign(sel.style, { display: "block", left: css.x + "px", top: css.y + "px", width: css.w + "px", height: css.h + "px" });
  sel.classList.toggle("drag", isDrag);
  label.replaceChildren();
  if (text) label.append(text);
  const dims = document.createElement("span");
  dims.className = text ? "dim" : "";
  dims.textContent = `${r.w} × ${r.h}`;
  label.append(dims);
  label.style.display = "block";
  const top = css.y - 26 >= 0 ? css.y - 26 : css.y + 6;
  label.style.left = Math.max(4, Math.min(css.x, window.innerWidth - label.offsetWidth - 4)) + "px";
  label.style.top = top + "px";
}

function hideBox() {
  sel.style.display = "none";
  label.style.display = "none";
}

function drawLoupe(e, p) {
  const ctx = zoom.getContext("2d");
  const half = Math.floor(LOUPE_CSS / ZOOM / 2);
  const span = half * 2 + 1;
  ctx.imageSmoothingEnabled = false;
  ctx.fillStyle = "#000";
  ctx.fillRect(0, 0, zoom.width, zoom.height);
  ctx.drawImage(frame, p.x - half, p.y - half, span, span, 0, 0, zoom.width, zoom.height);
  const cell = zoom.width / span;
  ctx.strokeStyle = "rgba(59,130,246,0.9)";
  ctx.lineWidth = Math.max(1, cell / 6);
  ctx.strokeRect(half * cell, half * cell, cell, cell);
  ctx.fillStyle = "rgba(59,130,246,0.35)";
  ctx.fillRect(0, half * cell + cell / 2 - 0.5, zoom.width, 1);
  ctx.fillRect(half * cell + cell / 2 - 0.5, 0, 1, zoom.height);
  coords.textContent = `X ${p.x}  Y ${p.y}`;
  const w = LOUPE_CSS + 2, h = loupe.offsetHeight || LOUPE_CSS + 24;
  let left = e.clientX + 24, top = e.clientY + 24;
  if (left + w > window.innerWidth) left = e.clientX - w - 24;
  if (top + h > window.innerHeight) top = e.clientY - h - 24;
  loupe.style.left = left + "px";
  loupe.style.top = top + "px";
  loupe.style.display = "block";
}

// ---------- toolbar ----------
function setTool(t) {
  if (textbox.style.display === "block") commitText();
  tool = t;
  toolbar.querySelectorAll("[data-tool]").forEach((b) => b.classList.toggle("active", b.dataset.tool === t));
  hint.innerHTML = t === "select"
    ? "<b>Click</b> a window or <b>drag</b> an area to save · <b>Enter</b> saves full screen · <b>Esc</b> cancels"
    : "Draw on the screen, then choose <b>Select</b> to pick the area to save · <b>Enter</b> saves full screen";
  if (t !== "select") hideBox();
}

function setColor(c) {
  color = c;
  toolbar.querySelectorAll(".swatch").forEach((b) => b.classList.toggle("active", b.dataset.color === c));
}

function setSize(i) {
  sizeIdx = i;
  const dot = $("size").firstElementChild;
  dot.style.width = dot.style.height = [6, 10, 14][i] + "px";
  $("size").title = `Size: ${SIZE_NAMES[i]}`;
}

function undo() {
  if (!anns.length) return;
  redoStack.push(anns.pop());
  redrawInk();
}

function redo() {
  if (!redoStack.length) return;
  anns.push(redoStack.pop());
  redrawInk();
}

const nextStep = () => anns.filter((a) => a.type === "step").length + 1;

function showChrome(visible) {
  toolbar.classList.toggle("away", !visible);
  hint.classList.toggle("away", !visible);
}

toolbar.querySelectorAll("[data-tool]").forEach((b) => (b.onclick = () => setTool(b.dataset.tool)));
toolbar.querySelectorAll(".swatch").forEach((b) => {
  // Set from script: the page's security policy blocks inline style="" attributes.
  b.style.backgroundColor = b.dataset.color;
  b.onclick = () => setColor(b.dataset.color);
});
$("size").onclick = () => setSize((sizeIdx + 1) % 3);
$("undo").onclick = undo;
$("redo").onclick = redo;
$("full").onclick = () => save(fullRect());
$("close").onclick = () => cancel("close button");

// ---------- text tool ----------
function openText(e, p) {
  textAt = p;
  const css = fontPx({ size: sizeIdx }) / sy();
  Object.assign(textbox.style, {
    display: "block", left: e.clientX + "px", top: e.clientY + "px",
    fontSize: css + "px", lineHeight: css * 1.25 + "px", color, width: "240px",
  });
  textbox.value = "";
  setTimeout(() => textbox.focus(), 0);
}

function commitText() {
  const text = textbox.value.trim();
  textbox.style.display = "none";
  if (text && textAt) {
    anns.push({ type: "text", x1: textAt.x, y1: textAt.y, x2: textAt.x, y2: textAt.y, text, color, size: sizeIdx });
    redoStack = [];
    redrawInk();
  }
  textAt = null;
}

textbox.addEventListener("keydown", (e) => {
  e.stopPropagation(); // keep Esc/Enter/Ctrl+Z inside the text box
  if (e.key === "Enter") commitText();
  if (e.key === "Escape") { textbox.value = ""; commitText(); }
});
textbox.addEventListener("blur", () => { if (textbox.style.display === "block") commitText(); });
textbox.addEventListener("mousedown", (e) => e.stopPropagation());

// ---------- saving ----------
function cancel(reason) {
  if (done) return;
  done = true;
  invoke("region_cancel", { reason: reason || null });
}

async function save(r) {
  if (done || r.w < 2 || r.h < 2) return;
  if (textbox.style.display === "block") commitText();
  done = true;
  if (!anns.length) {
    // Nothing drawn: Rust crops the original capture (lossless).
    return invoke("region_commit", { x: r.x, y: r.y, width: r.w, height: r.h });
  }
  try {
    const out = document.createElement("canvas");
    out.width = r.w;
    out.height = r.h;
    const ctx = out.getContext("2d");
    ctx.drawImage(frame, r.x, r.y, r.w, r.h, 0, 0, r.w, r.h);
    ctx.translate(-r.x, -r.y);
    for (const a of anns) render(ctx, a, 1);
    const blob = await new Promise((res) => out.toBlob(res, "image/png"));
    if (!blob) throw new Error("couldn't encode the image");
    await invoke("region_commit_png", new Uint8Array(await blob.arrayBuffer()));
  } catch (err) {
    // Never leave the overlay stuck over the screen.
    invoke("region_cancel", { reason: "saving drawings failed: " + err });
  }
}

// ---------- input ----------
const onChrome = (e) => e.target.closest && e.target.closest("#toolbar, #textbox");

window.addEventListener("keydown", (e) => {
  if (done) return;
  if (e.key === "Escape") {
    if (drawing) { drawing = null; redrawLive(); showChrome(true); return; }
    return cancel("escape");
  }
  if (e.key === "Enter") return save(fullRect());
  if (e.ctrlKey && (e.key === "z" || e.key === "Z") && !e.shiftKey) { e.preventDefault(); return undo(); }
  if (e.ctrlKey && (e.key === "y" || e.key === "Y" || ((e.key === "z" || e.key === "Z") && e.shiftKey))) { e.preventDefault(); return redo(); }
});
window.addEventListener("contextmenu", (e) => { e.preventDefault(); cancel("right-click"); });

window.addEventListener("mousedown", (e) => {
  if (e.button !== 0 || !info || done || onChrome(e)) return;
  if (textbox.style.display === "block") { commitText(); return; }
  const p = toImage(e);
  if (tool === "select") {
    press = p;
    dragging = false;
    return;
  }
  if (tool === "text") return openText(e, p);
  if (tool === "step") {
    anns.push({ type: "step", x1: p.x, y1: p.y, x2: p.x, y2: p.y, n: nextStep(), color, size: sizeIdx });
    redoStack = [];
    return redrawInk();
  }
  drawing = { type: tool, x1: p.x, y1: p.y, x2: p.x, y2: p.y, points: [p], color, size: sizeIdx };
  showChrome(false);
});

window.addEventListener("mousemove", (e) => {
  if (!info || done) return;
  if (onChrome(e) && !drawing && !press) { loupe.style.display = "none"; return; }
  const p = toImage(e);
  if (tool === "select") {
    if (press && !dragging && Math.hypot(p.x - press.x, p.y - press.y) > DRAG_THRESHOLD) {
      dragging = true;
      showChrome(false);
    }
    if (dragging) drawBox(rectBetween(press, p), "", true);
    else { hovered = hitTest(p); drawBox(hovered.rect, hovered.title, false); }
  } else if (drawing) {
    drawing.x2 = p.x;
    drawing.y2 = p.y;
    const last = drawing.points[drawing.points.length - 1];
    if (drawing.type === "pen" && Math.hypot(p.x - last.x, p.y - last.y) >= 2) drawing.points.push(p);
    redrawLive();
  }
  drawLoupe(e, p);
});

window.addEventListener("mouseup", (e) => {
  if (e.button !== 0 || done) return;
  const p = toImage(e);
  if (tool === "select" && press) {
    const r = dragging ? rectBetween(press, p) : (hovered || hitTest(p)).rect;
    press = null;
    dragging = false;
    showChrome(true);
    if (r.w < DRAG_THRESHOLD || r.h < DRAG_THRESHOLD) return;
    return save(r);
  }
  if (drawing) {
    const a = drawing;
    drawing = null;
    redrawLive();
    showChrome(true);
    const big = Math.abs(a.x2 - a.x1) >= 3 || Math.abs(a.y2 - a.y1) >= 3 || a.points.length > 2;
    if (!big) return;
    if (a.type !== "pen") delete a.points;
    anns.push(a);
    redoStack = [];
    redrawInk();
  }
});

// ---------- start ----------
(async function init() {
  try {
    info = await invoke("region_info");
  } catch (e) {
    return cancel("region_info failed: " + e);
  }
  k = Math.max(1, info.width / 2560);
  const dpr = window.devicePixelRatio || 1;
  zoom.width = zoom.height = Math.round(LOUPE_CSS * dpr);
  for (const c of [ink, live]) {
    c.width = Math.round(window.innerWidth * dpr);
    c.height = Math.round(window.innerHeight * dpr);
  }
  setTool("select");
  setColor(color);
  setSize(sizeIdx);

  frame.onload = () => {
    if (info.selftest) return runSelftest();
    invoke("region_ready");
  };
  frame.onerror = () => cancel("image failed to load: " + frame.src);
  // Custom protocols are exposed as http://<scheme>.localhost/ on Windows. The image
  // is served with CORS so the canvas stays readable when baking in drawings.
  const base = navigator.userAgent.includes("Windows") ? "http://nfshot.localhost" : "nfshot://localhost";
  frame.src = `${base}/region?t=${Date.now()}`;
})();

function runSelftest() {
  if (info.selftest_mode === "swatches") {
    // Report each swatch's rendered colour (the log line comes from region_cancel).
    const seen = [...toolbar.querySelectorAll(".swatch")]
      .map((b) => `${b.dataset.color}=${getComputedStyle(b).backgroundColor}`).join(" ");
    return cancel("swatches " + seen);
  }
  if (info.selftest_mode === "annotate") {
    // Middle half of the screen, with every drawing type plus a solid magenta block
    // at a known spot (40..120 px inside the region) that the test checks for.
    const r = { x: info.width / 4 | 0, y: info.height / 4 | 0, w: info.width / 2 | 0, h: info.height / 2 | 0 };
    const at = (dx, dy, w, h, type, extra) => ({ type, x1: r.x + dx, y1: r.y + dy, x2: r.x + dx + w, y2: r.y + dy + h, color: "#ef4444", size: 1, ...extra });
    anns.push(
      at(40, 40, 80, 80, "testfill", { color: "#ff00ff" }),
      at(200, 40, 200, 120, "rect"),
      at(200, 200, 200, 120, "ellipse"),
      at(450, 40, 200, 150, "arrow"),
      at(450, 220, 200, 0, "line"),
      at(700, 40, 0, 0, "pen", { points: [{ x: r.x + 700, y: r.y + 40 }, { x: r.x + 760, y: r.y + 90 }, { x: r.x + 820, y: r.y + 40 }] }),
      at(40, 350, 300, 60, "highlight", { color: "#facc15" }),
      at(40, 450, 0, 0, "text", { text: "NFShot test" }),
      at(700, 200, 0, 0, "step", { n: 1 }),
      at(40, 550, 200, 120, "blur"),
      at(300, 550, 200, 120, "pixelate"),
    );
    redrawInk();
    return save(r);
  }
  // Plain self-test: "click" the topmost detected window, or the middle half if none.
  const w = info.windows[0];
  save(w ? w.rect : { x: info.width / 4 | 0, y: info.height / 4 | 0, w: info.width / 2 | 0, h: info.height / 2 | 0 });
}
