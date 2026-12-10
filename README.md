<p align="center"><img src="assets/logo.png" width="112" alt="Portfifine logo"></p>

<h1 align="center">Portfifine Deck</h1>

A lightweight, open-source alternative to **fifine Control Deck** for the **fifine AmpliGame D6**
(Fifine's 15-key deck). It does what the official app does and adds features of its own:
* the same profiles and plugins;
* hold actions;
* auto-switching profiles;
* native Spotify, OBS and Discord control.

It uses a fraction of the official app's memory and disk. It is written in Rust and runs on
Windows 10/11.

Both USB revisions, `3142:0007` and `3142:0060`, are supported. See the
[hardware notes](docs/D6_REVISIONS.md) for the differences and verification scope.

> Portfifine is an independent project. It is not made by, affiliated with or endorsed by Fifine
> or Mirabox.

![The Portfifine editor: a 15-key deck with OBS, Spotify, Discord, timer and shortcut keys](docs/screenshots/editor.png)

## Why switch

These numbers come from the same PC and the same deck, with both apps idle
([full benchmark](docs/BENCHMARK.md)):

| | Portfifine | fifine Control Deck |
|---|---|---|
| Memory, in the tray | **28 MB** (1 process) | 373 MB (6 processes) |
| CPU, idle in the tray | **0.3%** of a core | 5.7% of a core |
| Window on screen | **0.4 s** | 1.5 s |
| Installed size | **~23 MB** | 885 MB |

The editor is a separate process that only runs while its window is open. When you close it, the
deck keeps working on a single 28 MB background process.

## Features

* **Stream Deck-style editor**:
  * drag actions onto keys;
  * profiles, pages and folders;
  * tap and hold, toggles and multi-actions;
  * Ctrl+Z undoes.
* **Built-in actions**:
  * keyboard shortcuts, media keys, volume and audio devices;
  * open apps and websites, close apps, type text;
  * Windows commands, mouse;
  * timer, soundboard, deck brightness and sleep.

  Every built-in key shows a colored icon and what it does ("CTRL+C", "Calculator"…) until you
  give it a title of your own. Media and volume keys go through Windows' media and audio
  controls, so they keep working while a game is in focus.
* **Native Spotify control**: play, pause, skip and change Spotify's own volume. No account or
  Premium needed.
* **Native OBS Studio control**: scenes, recording, streaming and audio (obs-websocket v5).
* **Native Discord control**:
  * mute and deafen, with the key red while active;
  * join a voice channel picked from a list of your servers' channels, or leave the one you are
    in. Channel keys show the channel's name and light up while you are in it.

  It needs a one-time setup ([below](#discord-setup)).
* **Visuals**:
  * SVG/PNG/JPG icons and animated GIF keys;
  * page backgrounds;
  * titles and colors, with or without outline.
* **Windows accent on the side RGB**: opt in under *System → Deck → RGB lighting* on
  AmpliGame D6 revision 1. Double-press the rear RGB button to allow PC lighting control.
  The strip follows Windows colour changes without polling or redrawing keys. See
  [setup and hardware scope](docs/RGB.md).
* **Stream Deck / StreamDock plugins**: install them from the Store or from a file. Plugins built
  for Fifine or Elgato (SDK v2/v3) run, whether native, Node.js or HTML. Each has its own settings
  window.
* **Store**: plugins, icon packs and ready-made profiles from the Mirabox catalog, the same one
  Fifine uses. It is filtered to Windows and the D6, and downloads go over HTTPS.
* **Import**: brings in the profiles from fifine Control Deck and Elgato Stream Deck on this PC.
* **Auto-switching**: the deck changes profile when an app comes into focus.
* **Languages**: English, Portuguese and Spanish. The app follows Windows' language, and you can
  change it in *System*.
* **Updates**: the editor checks this repository's releases when it opens. One click downloads the
  new installer, checks its SHA-256 against the one GitHub publishes and updates in place. Your
  profiles and settings are kept.
* **Device info**: the deck's serial number and firmware version. Portfifine also warns when
  fifine Control Deck is running and offers to close it.

## Screenshots

![Plugin store with the Mirabox catalog](docs/screenshots/store.png)

## Install

1. Download `Portfifine-Setup-<version>.exe` from [Releases](../../releases).
2. Close **fifine Control Deck**, since only one app can control the deck at a time. If it starts
   with Windows, turn that off in its settings or in Task Manager → Startup apps.
3. Run the installer. It does not need administrator rights and installs for your user only.

### Windows SmartScreen warning

The installer is not code-signed (signing certificates are paid). The first time, Windows may
show **"Windows protected your PC"**. To continue, click **More info → Run anyway**.

If you would rather not trust the prebuilt executable, build it yourself (below). All of the
code is here.

### Discord setup

Discord only lets its own approved apps, or an app's owner, control voice. So Portfifine connects
through a Discord application of your own, created once:

1. Open the [Discord Developer Portal](https://discord.com/developers/applications) and create an
   application. Any name works, e.g. Portfifine.
2. Under **OAuth2**:
   - copy the **Client ID** and the **Client Secret**;
   - under **Redirects**, add `http://localhost`.
3. In Portfifine, open **System → Discord**, paste both and click **Save and connect**.
4. Discord asks you to authorize the app. After that, Portfifine signs in by itself whenever
   Discord is running.

The Client Secret and the sign-in are stored encrypted for your Windows account in
`%APPDATA%\Portfifine\discord.dat`. They are never written to your profiles or to the logs.

If Portfifine says Discord is **running as administrator**, quit Discord and open it normally.
Windows does not let a normal program talk to an elevated one.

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
| `crates/core` | Profiles, pages, actions, deck logic and translations, with no Windows or UI code (testable) |
| `crates/portfifine` | The core (`portfifine.exe`): deck, actions, plugins, Spotify, OBS, Discord and tray |
| `crates/editor` | The editor (`portfifine-editor.exe`), built with [GPUI](https://www.gpui.rs) |
| `crates/inspector` | Plugin settings window and HTML plugin runner (WebView2) |
| `crates/winsys` | Windows integration: single instance, start with Windows, folders, language |
| `installer` | Inno Setup script |
| `docs` | [Architecture](docs/ARCHITECTURE.md) · [Benchmark](docs/BENCHMARK.md) |

Settings, profiles and imported icons live in `%APPDATA%\Portfifine`, and uninstalling keeps
them. The plugin web cache lives in `%LOCALAPPDATA%\Portfifine`.

## Troubleshooting

**The editor keeps saying "searching" for the deck.** Check the USB cable first. If the Deck page
says *Windows is slow to list USB devices*, a USB device is stuck (this can happen right after
an update closes the old core in the middle of a transfer). Unplug the deck's cable, wait a few
seconds and plug it back in; if that is not enough, unplug the other Fifine devices or restart
the PC. Portfifine finds the deck again by itself once Windows answers.

## Contributing

Pull requests are welcome. Please open them against the **`develop`** branch, not `main`:

* `main` holds what has been validated and released; every `vX.Y.Z` release is built from it.
* `develop` is where new work lands and gets tested. When it is validated, it is merged into `main`.

Before opening a PR, run `cargo test --workspace`. If you add support for another D6 hardware
revision, see [docs/D6_REVISIONS.md](docs/D6_REVISIONS.md): it is one row in a table.

## License

[MIT](LICENSE). `libspotifyctl.dll` in `third_party/` has its own MIT license.
