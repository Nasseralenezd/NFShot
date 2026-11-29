<div align="center">

<img src="src-tauri/icons/128x128@2x.png" alt="NFShot logo" width="120" />

# NFShot

**A fast, lightweight screenshot app for Windows: capture, annotate, and find every shot by day.**

![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-3B82F6)
![Built with Rust](https://img.shields.io/badge/built%20with-Rust-B7410E?logo=rust&logoColor=white)
![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)
![Idle RAM](https://img.shields.io/badge/idle%20RAM-~4%20MB-22C55E)
![Installer](https://img.shields.io/badge/installer-2.4%20MB-3B82F6)

[Features](#features) · [Download](#download) · [Shortcuts](#keyboard-shortcuts) · [Performance](#performance) · [Build from source](#build-from-source)

</div>

---

## Features

### 📸 Three ways to capture
| Mode | What it captures |
|---|---|
| **Full screen** | The whole monitor your mouse is on |
| **Region** | Any window, panel, or area you pick |
| **Active window** | The window you're working in |

### 🎯 Smart region capture
- **Auto-detect**: hover over the screen and the window or panel under your cursor lights up. Click once to capture it.
- **Drag to select** any area, with a live size label.
- **Magnifier** next to the cursor shows exact pixels and X/Y coordinates for precise selections.

### ✏️ Annotate before you save
A toolbar at the top of the region screen lets you mark up the shot before it's saved:

`Rectangle` · `Ellipse` · `Arrow` · `Line` · `Pen` · `Text` · `Highlighter` · `Step numbers` · `Blur` · `Pixelate`

Six colors, three sizes, and unlimited undo/redo. **Blur** and **Pixelate** hide names, chats, and personal info.

### 🗂️ A dashboard that stays organized
- Screenshots are grouped **by day** (Today, Yesterday, Friday 27 Nov…) in a clean 3-column grid.
- Each month gets its own folder. Older months move to **History**, one click away.
- Full-screen preview with arrow-key navigation, plus **Copy**, **Show in folder**, and **Open**.

### ⚙️ Settings
- **Custom shortcuts:** click **Change** and press any key combo.
- **Start with Windows:** NFShot waits quietly in the tray.
- **Capture sound:** a short camera-shutter click.
- **Copy to clipboard:** every new shot is ready to paste.

---

## Download

Get the latest installer from the [**Releases**](../../releases) page and run `NFShot_x.y.z_x64-setup.exe`.

> NFShot isn't code-signed yet, so Windows SmartScreen may warn you. Click **More info → Run anyway**.

**Requirements:** Windows 10 or 11 (64-bit). WebView2 is built into Windows 11 and installed automatically on Windows 10 if missing.

---

## Keyboard shortcuts

| Action | Default shortcut |
|---|---|
| Full screen | `Ctrl` + `Shift` + `1` |
| Region | `Ctrl` + `Shift` + `2` |
| Active window | `Ctrl` + `Shift` + `3` |

Change them any time in **Settings**. All captures are also in the tray menu.

**On the region screen:**

| Key | Action |
|---|---|
| Click | Capture the highlighted window or panel |
| Drag | Capture any area |
| `Enter` | Save the full screen (with your drawings) |
| `Ctrl` + `Z` / `Ctrl` + `Y` | Undo / redo a drawing |
| `Esc` or right-click | Cancel |

---

## Performance

NFShot spends almost all of its time waiting in the tray, so that's where it's built to be light. The capture engine, shortcuts, and tray are native Rust. The dashboard's interface only loads while it's open, and closing it frees that memory.

Measured on Windows 11 with each app's **whole process tree** (the app plus every helper process it starts), using *private working set*, the same figure as Task Manager's **Memory** column:

| App, idle in the tray | Processes | RAM |
|---|:-:|--:|
| **NFShot** | **1** | **4.1 MB** |
| ShareX | 1 | 75.8 MB |

With the dashboard open, the dashboard view (Microsoft Edge WebView2) adds its own processes. We measured **98.9 MB** in total with the dashboard loaded (6.2 MB for NFShot itself plus six WebView2 helpers). Closing the dashboard returns NFShot to tray-only mode.

> **How to check it yourself:** Task Manager's NFShot row shows only `nfshot.exe`. WebView2 helpers appear separately as *Microsoft Edge WebView2* while the dashboard is open.

---

## Where your screenshots go

```
Documents\NFShot\
├── 11-2026\
│   ├── NFShot_2026-11-29_14-02-05-123.png
│   └── ...
└── 12-2026\        ← created by the first screenshot of December
```

PNG files are named by date and time, so they sort correctly anywhere. Settings live in `%APPDATA%\com.nfshot.app\settings.json`.

---

## Build from source

**You need:** [Rust](https://rustup.rs), [Node.js](https://nodejs.org), and the Visual Studio C++ Build Tools.

```powershell
git clone https://github.com/Nasseralenezd/NFShot.git
cd NFShot
npm install
npm run dev      # run in development
npm run build    # installer → src-tauri\target\release\bundle\nsis\
```

### Tech stack
| Part | Built with |
|---|---|
| Capture, shortcuts, tray, window detection, file storage, sound | **Rust** (~1,400 lines) |
| App framework | **Tauri 2** |
| Dashboard and region/annotation overlay | **HTML, CSS, JavaScript** (~1,100 lines) in WebView2 |

### Project layout
```
ui/                    dashboard and region overlay (HTML / CSS / JS)
src-tauri/src/
├── lib.rs             app setup, tray, commands
├── capture.rs         full screen, window, and region capture
├── detect.rs          finds windows and panels for click-to-capture
├── hotkeys.rs         global shortcuts
├── storage.rs         month folders, listing, thumbnails
├── settings.rs        settings.json
└── sound.rs           shutter sound (generated in code, no audio file)
```

---

<div align="center">

Made with Rust 🦀 · Part of the **NF** family of apps

</div>
