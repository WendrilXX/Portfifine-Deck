# Portfifine architecture

The reference design is the Elgato Stream Deck (SDK v3). The target is the **fifine AmpliGame D6**
(USB 3142:0060):
* 15 LCD keys in a 3×5 grid;
* 128×128 images, measured on the device;
* no dials or touch strip;
* separate **press** and **release** events.

The layout matches the Stream Deck MK.2 (DeviceType 0, 3×5), so Elgato profiles and concepts map
1:1.

## Layers

```
┌──────────────┐  Snapshot (state to draw)         ┌──────────────────────────┐
│  UI (GPUI)   │ ◄──────────────────────────────── │                          │
│  editor      │ ──── Edit (editing commands) ───► │   core::Engine           │
└──────────────┘                                   │   (pure logic, tested)    │
┌──────────────┐  KeyDown/KeyUp                    │                          │
│ deck thread  │ ────────────────────────────────► │  profiles · pages ·      │
│ (HID)        │ ◄──── Face (what to show) ─────── │  folders · gestures ·    │
└──────────────┘                                   │  toggles · timers ·      │
┌──────────────┐  focused app                      │  auto-switching          │
│ foreground   │ ────────────────────────────────► │                          │
└──────────────┘                                   └──────┬───────────────────┘
┌──────────────┐  ◄──── Run(steps) ─────────────────────────┘
│ executor     │  shortcuts, media, audio, open/close apps, text, Spotify, OBS, waits
└──────────────┘
┌──────────────┐  ◄──── key events / ───► setTitle, setImage, setSettings…
│ plugin host  │  Stream Deck/StreamDock SDK over a local WebSocket
└──────────────┘
```

* **`deck`**: HID driver, with the protocol mapped on the hardware. It also reads the firmware
  version through a HID input report.
* **`core` (`deckcore`)**:
  * the data model, `Engine`, shortcut parser and IPC protocol;
  * the translation tables (`i18n`).
  * It has no Windows, GPUI or HID code: it takes `Input` and returns `Output`. All behavior is
    tested here (gestures, navigation, profile switching, sleep, timers).
* **`winsys`**:
  * single instance and the "show" signal;
  * start with Windows;
  * app folders, process list and the Windows UI language.
* **`portfifine`** → `portfifine.exe`, the **core**:
  * deck, engine and executor;
  * focus watcher, plugin host, Spotify, OBS;
  * tray icon.
  * It does not load GPUI and always runs, with `--background` when started with Windows. Idle,
    it is one process of about 28 MB ([benchmark](BENCHMARK.md)).
* **`editor`** → `portfifine-editor.exe`, the GPUI **interface**, which draws its own title bar.
  It opens on demand from the tray or Start menu. Closing the window ends the process and gives
  all of its memory back.
* **`inspector`** → `portfifine-inspector.exe`, a WebView2 window used two ways:
  * as the settings page (Property Inspector) of a plugin action;
  * hidden, to run plugins that are written as HTML pages.

  Plugin files are served from `http://pf.localhost/` (a custom protocol), so Workers and
  `fetch` work as they would in Stream Deck. The WebView2 cache lives in
  `%LOCALAPPDATA%\Portfifine\WebView2`.

### Two processes

```
portfifine.exe (always on)                  portfifine-editor.exe (only while editing)
  engine · deck · actions · tray   ◄─TCP──►   GPUI window
  127.0.0.1:<random port>          JSON lines
```

1. The core listens on `127.0.0.1` on a random port and writes `{port, token}` to
   `%APPDATA%\Portfifine\ipc.json`.
2. The editor must present the token in its first message (`Hello`).
3. It then gets the current `Snapshot`, sends `Edit`s and receives `Event`s:
   * state and keys;
   * deck connection, with serial and firmware;
   * plugins, OBS and fifine Control Deck status;
   * notices, `Focus` and `Shutdown`.

If the editor starts without the core running, it starts the core in the background. If the core
dies while the editor is open, the editor restarts it and reconnects. Each executable has its own
single instance.

## Data model (`library.json`)

| Elgato | Portfifine | Notes |
|---|---|---|
| Profile | `Profile { id, name, apps, pages }` | `apps` = executables that activate the profile (Smart Profile) |
| Page | `Page { keys[15] }` | navigation through *Next/Previous/Go to page* actions |
| Folder (Create Folder) | `Behavior::Folder { keys[15] }` | key 1 (top left) becomes **Back** automatically |
| Action instance + settings | `KeySlot { appearance, tap, hold }` | settings live on the key itself |
| Multi Action | `Behavior::Multi { steps }` | `Run` and `Wait(ms)` steps |
| Multi Action Switch / 2 states | `Behavior::Toggle { first, second, alt }` | alternates on each tap; `alt` = state 2 appearance |
| — (not in Elgato) | `hold` | action on **hold** ≥ 450 ms, possible because the D6 reports key release |

The library also holds the app-wide settings: language, brightness, sleep after inactivity,
rotation, chosen deck, OBS connection and the disabled plugins. It is saved atomically to `%APPDATA%\Portfifine\library.json`,
and the older `profile.json` is migrated automatically.

## Gestures

* A key **without** a hold action fires on **press**, for the lowest latency, as in Elgato.
* A key **with** a hold action waits:
  * released before 450 ms → tap;
  * held past 450 ms → hold, which fires once without waiting for release.

## Drawing keys

1. The `Engine` computes a `KeyFace` for each visible key and emits only the ones that
   **changed**. A face holds the title, color, icon, outline and dimming.
2. The deck thread renders the JPEG and keeps the current faces, so it can redraw everything after
   a reconnect.

Switching pages resends only what differs, because each image costs ~5–10 KB over USB.

## Auto-switching profiles

Every 500 ms the focus thread reads the executable of the active window. If a profile lists that
executable in `apps`, the engine switches to it. When you leave the app, the deck goes back to the
profile you picked by hand.

## Plugins

The host speaks the Elgato/StreamDock SDK:
* a local WebSocket server, with one process per plugin and the `{event, uuid}` handshake;
* the `keyDown`, `keyUp`, `willAppear`, `willDisappear`, `didReceiveSettings` and
  `titleParametersDidChange` events;
* the `setTitle`, `setImage`, `setState`, `showOk`, `showAlert`, `setSettings` and `openUrl`
  commands, plus the global settings.

Some events are ignored because the D6 has no such hardware: `dial*`, `touchTap` and
`setFeedback*`. Plugin images are resized to 128 px.

Plugins can be native executables, Node.js scripts or HTML pages. HTML pages run in a hidden
inspector. Every plugin is restarted if it crashes, up to a limit.

A settings page can connect before its key is on screen, for example when an action is dropped
onto a key. It waits until the engine reports the key.

Keys with empty settings get their settings page run once in the background. That page saves the
plugin's defaults, so the key works without the user opening the page first.

## Translations

The interface strings are written in Portuguese in the code. `tr`, `trf` and `tr_dyn` look them
up in the `core/src/i18n/{en,es}.tsv` tables, which hold one `pt<TAB>translation` per line. A
test checks that every translation keeps the same `{}` placeholders as the source string.

The language is `Auto` by default: it follows the Windows language, falling back to English. It
can be changed in *System*.
