# Portfifine Deck

A lightweight, open-source app for the **fifine AmpliGame D6** (Fifine's 15-key deck), built to
replace *fifine Control Deck*. Written in Rust, runs on Windows 10/11.

> Portfifine is an independent project. It is not made by, affiliated with or endorsed by Fifine
> or Mirabox.

> The app's interface is currently in Brazilian Portuguese; English is on the [roadmap](docs/ROADMAP.md).

## Features

* **Stream Deck-style editor**: drag actions onto keys, with profiles, pages, folders,
  tap/hold, toggles and multi-actions. Ctrl+Z undoes.
* **Built-in actions**: keyboard shortcuts, media, volume and audio devices, open apps and
  websites, type text, Windows commands, mouse, soundboard and deck brightness.
* **Native Spotify control**: play, pause, skip and change Spotify's own volume. No account or
  Premium needed.
* **Native OBS Studio control**: scenes, recording, streaming and audio (obs-websocket v5).
* **Visuals**: SVG/PNG/JPG icons, animated GIF keys, page backgrounds, titles and colors.
* **Stream Deck / StreamDock plugins**: Fifine and Elgato plugins (SDK v2/v3) run, each with
  its own settings window.
* **Store**: plugins, icon packs and ready-made profiles from the Mirabox catalog (the same one
  Fifine uses), filtered to Windows and the D6, downloaded over HTTPS.
* **Import**: brings in the profiles from fifine Control Deck and Elgato Stream Deck on this PC.
* **Auto-switching**: the deck changes profile when an app comes into focus.
* **Light**: the core lives in the tray and uses little memory. The editor only opens when you
  need it and fully exits when closed.

## Install

1. Download `Portfifine-Setup-<version>.exe` from [Releases](../../releases).
2. Close **fifine Control Deck**. Only one app can control the deck at a time. If it starts with
   Windows, turn that off in its settings or in Task Manager → Startup apps.
3. Run the installer. It does not need administrator rights and installs for your user only.

### Windows SmartScreen warning

The installer is not code-signed (signing certificates are paid). The first time, Windows may
show **"Windows protected your PC"**. To continue, click **More info → Run anyway**.

If you would rather not trust the prebuilt executable, build it yourself (below). All of the
code is here.

## Build

You need:

* [Rust](https://rustup.rs) (MSVC toolchain) and the Windows SDK (comes with Visual Studio
  Build Tools)
* [Inno Setup 6](https://jrsoftware.org/isdl.php), only to build the installer

```powershell
cargo test --workspace          # tests
cargo build --release           # executables in target\release
.\build-installer.ps1           # installer in dist\
```

To try it without installing, run `target\release\portfifine.exe` (the core, which sits in the
tray) and open the editor from the tray icon.

## Layout

| Folder | What it is |
|---|---|
| `crates/deck` | USB driver for the D6 (HID protocol) |
| `crates/core` | Profiles, pages, actions and deck logic, with no Windows or UI code (testable) |
| `crates/portfifine` | The core (`portfifine.exe`): deck, actions, plugins, Spotify, OBS and tray |
| `crates/editor` | The editor (`portfifine-editor.exe`), built with [GPUI](https://www.gpui.rs) |
| `crates/inspector` | Plugin settings window (WebView2) |
| `crates/winsys` | Windows integration: single instance, start with Windows, folders |
| `installer` | Inno Setup script |
| `docs` | [Architecture](docs/ARCHITECTURE.md) and [roadmap](docs/ROADMAP.md) (in Portuguese) |

Data lives in `%APPDATA%\Portfifine`. Uninstalling keeps your profiles.

## License

[MIT](LICENSE). `libspotifyctl.dll` in `third_party/` has its own MIT license.
