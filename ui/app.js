const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const MONTHS = ["January", "February", "March", "April", "May", "June", "July",
  "August", "September", "October", "November", "December"];
const SHORT_MONTHS = MONTHS.map((m) => m.slice(0, 3));
const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const ACTION_LABELS = {
  full: ["Full screen", "The whole monitor your mouse is on"],
  region: ["Region", "Drag to select part of the screen"],
  window: ["Active window", "The window you're working in"],
};

const state = {
  view: "month",
  months: null,     // { current, root, months: [{folder, year, month, count}] }
  folder: null,     // month folder being shown, e.g. "11-2026"
  shots: [],        // shots for that folder, newest first
  settings: null,
  newestPath: null, // highlight the screenshot that just arrived
  lightboxIndex: -1,
};

const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text != null) n.textContent = text;
  return n;
};

// ---------- helpers ----------

function folderTitle(folder) {
  const [m, y] = folder.split("-");
  return `${MONTHS[Number(m) - 1]} ${y}`;
}

function dayLabel(dateStr) {
  const [y, m, d] = dateStr.split("-").map(Number);
  const date = new Date(y, m - 1, d);
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  const diff = Math.round((today - date) / 86400000);
  const pretty = `${d} ${SHORT_MONTHS[m - 1]}`;
  if (diff === 0) return ["Today", pretty];
  if (diff === 1) return ["Yesterday", pretty];
  return [WEEKDAYS[date.getDay()], pretty];
}

function prettyKeys(keys) {
  return keys.split("+").map((k) => {
    if (/^Key[A-Z]$/.test(k)) return k.slice(3);
    if (/^Digit\d$/.test(k)) return k.slice(5);
    if (/^Numpad\d$/.test(k)) return "Num " + k.slice(6);
    const map = { Control: "Ctrl", Super: "Win", Meta: "Win", PrintScreen: "PrtSc",
      ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
      Backquote: "`", Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]",
      Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/", Backslash: "\\" };
    return map[k] || k;
  });
}

function kbdGroup(keys) {
  const wrap = el("span", "keys-view");
  prettyKeys(keys).forEach((k) => wrap.appendChild(el("kbd", null, k)));
  return wrap;
}

let toastTimer;
function toast(msg, isError = false) {
  const t = $("toast");
  t.textContent = msg;
  t.className = "toast" + (isError ? " error" : "");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.add("hidden"), isError ? 5000 : 2200);
}

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    toast(String(e), true);
    throw e;
  }
}

// ---------- data ----------

async function loadMonths() {
  state.months = await call("get_months");
  if (!state.folder) state.folder = state.months.current;
  renderSidebar();
}

async function loadShots() {
  state.shots = await call("list_shots", { folder: state.folder });
  renderGallery();
}

async function refresh() {
  await loadMonths();
  if (state.view === "month") await loadShots();
}

// ---------- rendering ----------

function renderSidebar() {
  const { current, months } = state.months;
  const currentInfo = months.find((m) => m.folder === current);
  $("current-count").textContent = currentInfo ? currentInfo.count : "";

  const isCurrent = state.view === "month" && state.folder === current;
  $("nav-current").classList.toggle("active", isCurrent);
  $("nav-shortcuts").classList.toggle("active", state.view === "shortcuts");

  const history = $("history");
  history.replaceChildren();
  const old = months.filter((m) => m.folder !== current);
  if (!old.length) {
    history.appendChild(el("div", "empty", "Older months show up here"));
  }
  for (const m of old) {
    const b = el("button", "nav-item");
    b.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>';
    b.appendChild(el("span", null, m.folder));
    b.appendChild(el("span", "count", String(m.count)));
    b.title = folderTitle(m.folder);
    b.classList.toggle("active", state.view === "month" && state.folder === m.folder);
    b.onclick = () => showMonth(m.folder);
    history.appendChild(b);
  }
}

function renderGallery() {
  const g = $("gallery");
  g.replaceChildren();

  if (!state.shots.length) {
    const isCurrent = state.folder === state.months.current;
    const box = el("div", "empty-state");
    box.appendChild(el("h2", null, isCurrent ? "Take your first screenshot this month" : "No screenshots in this month"));
    box.appendChild(el("p", "muted", isCurrent
      ? "Use one of your shortcuts or the tray menu. Screenshots are saved here automatically."
      : "This folder is empty."));
    if (isCurrent && state.settings) {
      const keys = el("div", "keys");
      for (const s of state.settings.shortcuts) {
        const row = el("div");
        row.appendChild(el("span", null, ACTION_LABELS[s.action][0]));
        row.appendChild(kbdGroup(s.keys));
        keys.appendChild(row);
      }
      box.appendChild(keys);
    }
    g.appendChild(box);
    return;
  }

  // Group by day (shots are already newest first).
  const groups = [];
  for (const [i, shot] of state.shots.entries()) {
    let grp = groups[groups.length - 1];
    if (!grp || grp.date !== shot.date) {
      grp = { date: shot.date, items: [] };
      groups.push(grp);
    }
    grp.items.push({ shot, index: i });
  }

  for (const grp of groups) {
    const [name, pretty] = dayLabel(grp.date);
    const head = el("div", "day");
    head.appendChild(el("strong", null, name));
    head.appendChild(el("span", null, pretty));
    head.appendChild(el("span", "n", `· ${grp.items.length}`));
    g.appendChild(head);

    const grid = el("div", "grid");
    for (const { shot, index } of grp.items) {
      const b = el("button", "shot");
      b.title = shot.name;
      if (shot.path === state.newestPath) b.classList.add("new");
      const img = el("img");
      img.loading = "lazy";
      img.decoding = "async";
      img.alt = shot.name;
      // Small cached thumbnail; the full image only loads in the preview.
      img.src = convertFileSrc(shot.thumb || shot.path);
      b.appendChild(img);
      b.appendChild(el("span", "time", shot.time));
      b.onclick = () => openLightbox(index);
      grid.appendChild(b);
    }
    g.appendChild(grid);
  }
}

function renderShortcuts() {
  const list = $("shortcut-list");
  list.replaceChildren();
  for (const s of state.settings.shortcuts) {
    const row = el("div", "sc-row");
    const info = el("div", "info");
    info.appendChild(el("div", "row-title", ACTION_LABELS[s.action][0]));
    info.appendChild(el("div", "muted", ACTION_LABELS[s.action][1]));
    if (s.error) info.appendChild(el("div", "err", s.error));
    row.appendChild(info);

    const keysSlot = el("div");
    keysSlot.appendChild(kbdGroup(s.keys));
    row.appendChild(keysSlot);

    const btn = el("button", "btn ghost", "Change");
    btn.onclick = () => recordShortcut(s.action, keysSlot, info, btn);
    row.appendChild(btn);
    list.appendChild(row);
  }
  $("copy-toggle").checked = state.settings.copy_to_clipboard;
  $("startup-toggle").checked = state.settings.start_with_windows;
  $("sound-toggle").checked = state.settings.play_sound;
}

// ---------- shortcut recording ----------

let stopRecording = null;

function recordShortcut(action, slot, info, btn) {
  if (stopRecording) stopRecording();
  invoke("set_recording", { on: true });
  const prompt = el("span", "recording", "Press new keys… (Esc to cancel)");
  slot.replaceChildren(prompt);
  btn.textContent = "Cancel";
  info.querySelector(".err")?.remove();

  const modsOf = (e) => [
    e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super",
  ].filter(Boolean);

  const finish = async (keys) => {
    cleanup();
    if (keys) {
      try {
        await invoke("set_shortcut", { action, keys });
        toast("Shortcut saved");
      } catch (e) {
        state.settings = await invoke("get_settings");
        renderShortcuts();
        const row = [...$("shortcut-list").children][state.settings.shortcuts.findIndex((s) => s.action === action)];
        row?.querySelector(".info")?.appendChild(el("div", "err", String(e)));
        return;
      }
    }
    state.settings = await invoke("get_settings");
    renderShortcuts();
  };

  const onKey = (e) => {
    e.preventDefault();
    e.stopPropagation();
    const isMod = ["Control", "Shift", "Alt", "Meta", "OS"].includes(e.key);
    if (e.type === "keydown" && e.key === "Escape" && !modsOf(e).length) return finish(null);
    if (isMod) {
      const m = modsOf(e);
      prompt.textContent = m.length ? m.map((k) => prettyKeys(k)[0]).join(" + ") + " + …" : "Press new keys… (Esc to cancel)";
      return;
    }
    // Windows only sends keyup for PrintScreen, so accept it there.
    if (e.type === "keyup" && e.code !== "PrintScreen") return;
    finish([...modsOf(e), e.code].join("+"));
  };

  function cleanup() {
    window.removeEventListener("keydown", onKey, true);
    window.removeEventListener("keyup", onKey, true);
    invoke("set_recording", { on: false });
    stopRecording = null;
  }

  window.addEventListener("keydown", onKey, true);
  window.addEventListener("keyup", onKey, true);
  btn.onclick = () => finish(null);
  stopRecording = cleanup;
}

// ---------- navigation ----------

async function showMonth(folder) {
  if (stopRecording) stopRecording();
  state.view = "month";
  state.folder = folder;
  $("view-month").classList.remove("hidden");
  $("view-shortcuts").classList.add("hidden");
  renderSidebar();
  await loadShots();
  $("view-month").scrollTop = 0;
}

async function showShortcuts() {
  state.view = "shortcuts";
  state.settings = await call("get_settings");
  $("view-month").classList.add("hidden");
  $("view-shortcuts").classList.remove("hidden");
  renderSidebar();
  renderShortcuts();
}

// ---------- lightbox ----------

function openLightbox(i) {
  state.lightboxIndex = i;
  const shot = state.shots[i];
  if (!shot) return closeLightbox();
  $("lb-img").src = convertFileSrc(shot.path);
  $("lb-img").alt = shot.name;
  const [name, pretty] = dayLabel(shot.date);
  $("lb-name").textContent = `${name}, ${pretty} · ${shot.time}`;
  $("lb-prev").classList.toggle("hidden", i <= 0);
  $("lb-next").classList.toggle("hidden", i >= state.shots.length - 1);
  $("lightbox").classList.remove("hidden");
}

function closeLightbox() {
  state.lightboxIndex = -1;
  $("lightbox").classList.add("hidden");
  $("lb-img").removeAttribute("src");
}

const currentShot = () => state.shots[state.lightboxIndex];

$("lb-close").onclick = closeLightbox;
$("lb-prev").onclick = () => openLightbox(state.lightboxIndex - 1);
$("lb-next").onclick = () => openLightbox(state.lightboxIndex + 1);
$("lb-open").onclick = () => call("open_shot", { path: currentShot().path });
$("lb-reveal").onclick = () => call("reveal_shot", { path: currentShot().path });
$("lb-copy").onclick = async () => {
  await call("copy_shot", { path: currentShot().path });
  toast("Copied to clipboard");
};
$("lightbox").addEventListener("click", (e) => {
  if (e.target.id === "lightbox") closeLightbox();
});
window.addEventListener("keydown", (e) => {
  if (state.lightboxIndex < 0) return;
  if (e.key === "Escape") closeLightbox();
  if (e.key === "ArrowLeft" && state.lightboxIndex > 0) openLightbox(state.lightboxIndex - 1);
  if (e.key === "ArrowRight" && state.lightboxIndex < state.shots.length - 1) openLightbox(state.lightboxIndex + 1);
});

// ---------- wiring ----------

$("nav-current").onclick = () => showMonth(state.months.current);
$("nav-shortcuts").onclick = showShortcuts;
$("open-root").onclick = () => call("open_root");
$("reset-shortcuts").onclick = async () => {
  if (stopRecording) stopRecording();
  try { await invoke("reset_shortcuts"); toast("Shortcuts reset"); } catch (e) { toast(String(e), true); }
  state.settings = await call("get_settings");
  renderShortcuts();
};
$("copy-toggle").onchange = (e) => call("set_copy_to_clipboard", { on: e.target.checked });
$("sound-toggle").onchange = (e) => call("set_play_sound", { on: e.target.checked });
$("startup-toggle").onchange = async (e) => {
  const on = e.target.checked;
  try {
    await invoke("set_start_with_windows", { on });
    toast(on ? "NFShot will start with Windows" : "NFShot won't start with Windows");
  } catch (err) {
    e.target.checked = !on; // put the switch back if Windows refused
    toast(String(err), true);
  }
};

listen("shot-taken", async ({ payload }) => {
  state.newestPath = payload.path;
  const wasOnCurrent = state.view === "month" && state.folder === state.months?.current;
  await loadMonths();
  // A new month just started: follow it if the user was looking at "This month".
  if (wasOnCurrent) state.folder = state.months.current;
  if (state.view === "month") await loadShots();
  renderSidebar();
  toast(`Saved to ${payload.folder}`);
});

listen("shot-error", ({ payload }) => toast(String(payload), true));

// Pick up files added or removed outside the app.
window.addEventListener("focus", () => { refresh().catch(() => {}); });

(async function init() {
  state.settings = await call("get_settings").catch(() => null);
  await refresh();
})();
