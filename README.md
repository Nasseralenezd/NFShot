<div align="center">

<img src="assets/logo-256.png" alt="NFShot logo" width="120" />

# NFShot

**A fast, lightweight screenshot app for Windows: capture, annotate, and find every shot by day.**

![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-3B82F6)
![100% Rust](https://img.shields.io/badge/100%25-Rust-B7410E?logo=rust&logoColor=white)
![Idle RAM](https://img.shields.io/badge/idle%20RAM-~1.5%20MB-22C55E)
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

### 🎞️ A dashboard like a contact sheet
- Every day is laid out **three shots across**, newest first, each with its number and time.
- The newest shot is **already ringed in red** when you open the window, so copying it is one press away.
- Each month gets its own folder. Older months move to **History**, one click away.
- Full-size preview with arrow-key navigation.

### ✅ Pick one or many
- **Right-click** any shot for a small menu with **Copy** first.
- Click to pick, `Ctrl`+click to add, `Shift`+click for a range.
- **Copy**, **Move** or **Delete** everything you picked in one go.
- Delete shows **Undo** first, then sends the files to the **Recycle Bin**.

### 🖍️ Edit shots you already saved
- Open any saved shot with the same tools as the region screen, plus **Crop**.
- **Save a copy** makes a new shot. The original is never changed.

### ⚙️ Settings
- **Custom shortcuts:** click **Change** and press any key combo, including `PrtSc`.
- **Start with Windows:** NFShot waits quietly in the tray.
- **Capture sound:** a short camera-shutter click.
- **Copy to clipboard:** every new shot is ready to paste.

---

## Download

Get the latest installer from the [**Releases**](../../releases) page and run `NFShot_x.y.z_x64-setup.exe`.

- Installs for your user only (no admin prompt) into `%LOCALAPPDATA%\NFShot`, and updates an older version in place.
- NFShot isn't code-signed yet, so Windows SmartScreen may warn you. Click **More info → Run anyway**.

**Requirements:** Windows 10 or 11 (64-bit) with a graphics driver that supports OpenGL 2+ (any normal PC). Remote Desktop sessions and some virtual machines lack it, so the dashboard and region windows can't open there.

---

## Keyboard shortcuts

| Action | Default shortcut |
|---|---|
| Full screen | `Ctrl` + `Shift` + `1` |
| Region | `Ctrl` + `Shift` + `2` |
| Active window | `Ctrl` + `Shift` + `3` |

Change them any time in **Settings**. Every capture is also in the tray menu.

**In the dashboard:**

| Key | Action |
|---|---|
| Arrow keys | Move between shots |
| `Enter` | Open the preview |
| `Ctrl` + `C` | Copy what's picked |
| `E` | Edit the picked shot |
| `Delete` | Delete what's picked (with Undo) |
| `Ctrl` + `A` / `Esc` | Pick everything / nothing |
| `Ctrl` + `S` | Save a copy, in the editor |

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

NFShot is written entirely in Rust, with no browser engine and no web UI. It's split so the part that's always running stays tiny:

| Process | When it runs | What it does |
|---|---|---|
| `nfshot.exe` | Always (tray) | Tray icon, global shortcuts, full-screen and window captures |
| `nfshot.exe --dashboard` | While the dashboard is open | The dashboard window. Exits when you close it |
| `nfshot.exe --overlay` | While you pick a region | The region screen and toolbar. Exits right after saving |

Graphics drivers stay loaded in a process once a window has used them, so the windows run as their own short-lived processes. When you close one, every byte it used goes back to Windows.

Measured on Windows 11 with each app's **whole process tree** (the app plus any helper processes), using *private working set*, the same figure as Task Manager's **Memory** column:

| App, idle in the tray | Processes | RAM |
|---|:-:|--:|
| **NFShot 0.2** | **1** | **1.5 MB** |
| NFShot 0.2, after two 4K captures | 1 | 1.9 MB |
| NFShot 0.1 (Tauri + WebView2) | 1 | 4.1 MB |
| ShareX | 1 | 75.8 MB |

`nfshot.exe` is a single 6.4 MB file, and the installer is 2.4 MB.

---

## Where your files go

```
Documents\NFShot\
├── 11-2026\
│   ├── NFShot_2026-11-29_14-02-05-123.png
│   └── ...
└── 12-2026\        ← created by the first screenshot of December
```

- **Screenshots:** PNG files named by date and time, so they sort correctly anywhere.
- **Settings:** `%APPDATA%\com.nfshot.app\settings.json`
- **Thumbnails:** `%LOCALAPPDATA%\com.nfshot.app\thumbs`

Uninstalling removes the app and its thumbnails. Your screenshots and settings are kept.

---

## Build from source

**You need:** [Rust](https://rustup.rs) and the Visual Studio C++ Build Tools. Building the installer also needs [NSIS](https://nsis.sourceforge.io).

```powershell
git clone https://github.com/Nasseralenezd/NFShot.git
cd NFShot
cargo run --release          # run NFShot
cargo test                   # unit tests
.\build-installer.ps1        # nfshot.exe + installer → dist\
```

### Tech stack (~6,000 lines of Rust)
| Part | Crate |
|---|---|
| Dashboard and region windows | [`egui`](https://github.com/emilk/egui) / `eframe` (OpenGL) |
| Tray icon and global shortcuts | `tray-icon`, `global-hotkey` |
| Screen capture | `xcap`, plus Win32 window detection |
| Drawing onto screenshots | `tiny-skia` (shapes), `ab_glyph` (text), `image` (blur, pixelate, PNG/JPEG) |
| Start with Windows | `auto-launch` |
| Folder picker | `rfd` |

The interface is set in [Barlow Semi Condensed](https://github.com/jpt/barlow), under the SIL Open Font License (`assets/fonts/OFL.txt`).

### Project layout
```
src/
├── main.rs        one exe, three roles (background / --dashboard / --overlay)
├── daemon.rs      background process: tray, shortcuts, captures, starts the windows
├── dashboard.rs   dashboard window: contact sheet, History, preview, Settings
├── dashboard/     interaction test for the dashboard
├── editor.rs      editing a saved shot
├── overlay.rs     region window: hover detect, click or drag to capture
├── canvas.rs      drawing tools shared by the editor and the region window
├── titlebar.rs    the dashboard's title bar
├── files.rs       move, copy and delete to the Recycle Bin
├── bake.rs        annotations and drawing them into the saved PNG
├── capture.rs     screen and window capture, save, clipboard, sound
├── detect.rs      finds windows and panels for click-to-capture
├── hotkeys.rs     global shortcuts
├── ipc.rs         messages between the dashboard and the background process
├── storage.rs     month folders, listing, thumbnails
├── settings.rs    settings.json
├── sound.rs       shutter sound (generated in code, no audio file)
├── paths.rs       app folders
└── ui.rs          fonts, colors, icons, controls
installer/nfshot.nsi   Windows installer
```

---

<div align="center">

Made with Rust 🦀 · Part of the **NF** family of apps

</div>
