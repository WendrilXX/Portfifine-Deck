# Portfifine architecture

The reference design is the Elgato Stream Deck (SDK v3). The target is the **fifine AmpliGame D6**
(USB 3142:0007 and 3142:0060):
* 15 LCD keys in a 3×5 grid;
* 128×128 canonical artwork, encoded as 105×105 on 0007 and 128×128 on 0060
  ([revision parameters and verification](D6_REVISIONS.md));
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
│ executor     │  shortcuts, media, audio, open/close apps, text, Spotify, OBS, Discord, waits
└──────────────┘
┌──────────────┐  ◄──── key events / ───► setTitle, setImage, setSettings…
│ plugin host  │  Stream Deck/StreamDock SDK over a local WebSocket
└──────────────┘
┌──────────────┐  ──── OBS / Discord status ──► engine (live key colors and titles)
│ OBS, Discord │  obs-websocket v5 · Discord RPC over a named pipe
└──────────────┘
```

* **`deck`**: HID driver, with the protocol mapped on the hardware.
  * Reads the firmware version through a HID input report.
  * On PID 0060, moves every picture 7 px to the right (`SCREEN_OFFSET_X`), because its screens sit a
    little to the left under the key caps. This happens after the rotation, so it stays right with
    the deck on its side. PID 0007 uses no horizontal correction.
* **`core` (`deckcore`)**:
  * the data model, `Engine`, shortcut parser and IPC protocol;
  * the translation tables (`i18n`);
  * the built-in key icons (`symbol`) and the Discord types (`discord`).
  * It has no Windows, GPUI or HID code: it takes `Input` and returns `Output`. All behavior is
    tested here (gestures, navigation, profile switching, sleep, timers).
* **`winsys`**:
  * single instance and the "show" signal;
  * start with Windows;
  * app folders, process list and the Windows UI language.
* **`portfifine`** → `portfifine.exe`, the **core**:
  * deck, engine and executor;
  * focus watcher, plugin host, Spotify, OBS, Discord, Windows media sessions;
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
   * plugins, OBS, Discord and fifine Control Deck status;
   * notices, `Focus` and `Shutdown`.

   Discord credentials go in a separate request (`Request::Discord`), straight to the Discord
   client, so they never pass through the engine or the library.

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
rotation, chosen deck, OBS connection and the disabled plugins.
The optional `sync_rgb_with_windows` setting follows the Windows accent on verified side RGB
hardware. Missing settings default to off. The engine forwards changes to the owning device
thread; [the RGB module](RGB.md) owns the Windows subscription and bounded colour reapplication.
* It is saved atomically to `%APPDATA%\Portfifine\library.json`.
* The older `profile.json` is migrated automatically.
* Discord's credentials are **not** in the library: they live encrypted in `discord.dat` (see
  [Discord](#discord)).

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

**Built-in keys** get `FaceIcon::Symbol`:
* **Icon:** a line icon tinted by family (system blue, audio green, OBS red…). The table is
  `deckcore::symbol`.
* **Caption:** what the key does (`Action::label`), unless the user gave the key a title.
* **Live keys keep their state:** microphone, OBS and Discord keys show it instead of the caption.
* **Same pictures on both sides:** the deck (`keyart`) and the editor's preview (`keycap`) embed
  the same SVGs from `crates/editor/assets/icons`.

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

## Media keys and simulated input

A simulated key goes to the focused window first. Games that read the keyboard themselves
swallow it, so the core avoids simulated keys where it can:

**Play/pause, next, previous, stop**
1. These go to the player Windows considers current, through its media sessions (the controls in
   the volume flyout).
2. The core only asks for what the player says it offers. A browser tab often offers next/previous
   only in playlists, and Windows would answer "done" anyway.
3. Otherwise it falls back to the media key.

**Volume and mute keys** go straight to the audio device (Core Audio, 2 % steps).

**Microphone mute** also mutes the "communications" microphone when it is a different device,
since Discord and Teams use that one.

**Windows commands** open their program directly (`taskmgr`, `explorer`, `ms-screenclip:`)
instead of pressing a shortcut.

**Shortcuts and typed text** still use `SendInput`, now with each key's hardware scan code, which
games that use DirectInput or raw input read.

## Discord

The core talks to the Discord desktop app through Discord's local command channel (RPC), the
named pipe `\\.\pipe\discord-ipc-N`. It is the same channel the Stream Deck plugin uses, and the
new Discord Phoenix client answers it too. The client is `crates/portfifine/src/discord.rs`, one
thread that owns the pipe.

**Frames:** opcode (u32 LE), length (u32 LE), then a JSON body. The opcodes are 0 handshake,
1 frame, 2 close, 3 ping and 4 pong.

**Signing in:**
1. Handshake with the user's Client ID. The answer is `READY`, or a close with code 4000 when the
   Client ID is wrong.
2. With a saved refresh token: exchange it at `https://discord.com/api/oauth2/token`.
3. Without one:
   1. Send `AUTHORIZE` with the scopes `rpc`, `rpc.voice.read` and `rpc.voice.write`. Discord shows
      its "Authorize" window.
   2. Exchange the returned code for tokens. The redirect `http://localhost` must be listed in the
      user's app.
4. `AUTHENTICATE` with the access token.

**Following state:**
1. `GET_VOICE_SETTINGS` and `GET_SELECTED_VOICE_CHANNEL` read the current state.
2. `SUBSCRIBE` to `VOICE_SETTINGS_UPDATE` and `VOICE_CHANNEL_SELECT`, so changes made in Discord
   itself reach the keys.
3. `GET_GUILDS` and `GET_CHANNELS` list the voice channels (types 2 and 13) for the editor's
   picker and the keys' titles.

**Key actions:**

| Action | Command |
|---|---|
| Mute | `SET_VOICE_SETTINGS {mute}` (while deafened it undeafens too, like Discord's button) |
| Deafen | `SET_VOICE_SETTINGS {deaf}` |
| Join a voice channel | `SELECT_VOICE_CHANNEL {channel_id, force}` |
| Leave | `SELECT_VOICE_CHANNEL {channel_id: null}` |

Push to talk is not available through RPC.

**Why each user needs their own app:** Discord grants the voice scopes only to apps it approved
and to an app's own developers. So each user creates an application in the Developer Portal; the
steps are in the README.

**Storage:**
* The Client ID, the Client Secret and the refresh token are encrypted with DPAPI for the current
  Windows user, in `%APPDATA%\Portfifine\discord.dat`.
* They never reach the library, the logs or the editor. The editor only gets the Client ID back,
  to fill its field.

**Connection:** the client reconnects when Discord restarts and keeps working across Discord
updates.

## Translations

The interface strings are written in Portuguese in the code. `tr`, `trf` and `tr_dyn` look them
up in the `core/src/i18n/{en,es}.tsv` tables, which hold one `pt<TAB>translation` per line. A
test checks that every translation keeps the same `{}` placeholders as the source string.

The language is `Auto` by default: it follows the Windows language, falling back to English. It
can be changed in *System*.
