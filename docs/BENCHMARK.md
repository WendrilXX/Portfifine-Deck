# Portfifine vs fifine Control Deck: resource use

Measured on 2026-12-03 on one PC, with the same fifine AmpliGame D6 connected to both apps.

| | |
|---|---|
| PC | AMD Ryzen 7 7800X3D (8 cores, 16 threads), 16 GB RAM, Windows 11 Pro |
| Portfifine | 0.1.0 (release build) |
| fifine Control Deck | 3.10.201.0506 |

## Results

The numbers are averages over 60 s with the app idle. Memory is the working set, the RAM the
processes actually occupy. CPU is shown as a percentage of **one** core, and 100% means one core
fully busy.

### Running in the background (tray), app only

This is the state the app spends most of its time in: the deck works and no window is open.

| | Portfifine | fifine Control Deck |
|---|---|---|
| Processes | **1** | 6 (main app + 5 Chromium/CEF) |
| Memory (working set) | **28 MB** | 373 MB |
| Memory (private) | **13 MB** | 221 MB |
| CPU, idle | **0.3%** of a core | 5.7% of a core |
| Threads / handles | **17 / 262** | 202 / 4,473 (plugins included) |

On this PC fifine Control Deck also ran 4 plugins: a VS Code plugin, a Spotify plugin, a volume
controller and a Qt helper. They add 7 processes and about 120 MB, for a total of 13 processes
and 493 MB. They are left out of the table above. Portfifine runs plugins as separate processes
too, so a plugin costs about the same in both apps.

### Editor window open

| | Portfifine | fifine Control Deck |
|---|---|---|
| Processes | 2 (core + editor) | same 6 as in the tray |
| Memory (working set) | **140–150 MB** | ~373 MB (no change when the window opens) |
| CPU, idle | 1–4% of a core | ~6–7% of a core |

Portfifine's editor is a separate process. Closing its window ends that process and gives all
of its memory back. fifine Control Deck keeps its whole interface loaded while it sits in the
tray.

### Startup and disk

| | Portfifine | fifine Control Deck |
|---|---|---|
| Background service ready | **0.06 s** | — |
| Window on screen | **0.4 s** | 1.5 s |
| Installed size | **~23 MB, 7 files** | 885 MB, 1,977 files |
| Installer | 7.2 MB | — |

## How it was measured

* **Background (tray) state:** each app was started in its background mode (`portfifine.exe
  --background`, `fifine Control Deck.exe --RunInBackground`). Measurement started 20–30 s
  later, once start-up work had settled.
* **Process tree:** the whole tree under the app's main process was collected, so Chromium (CEF)
  and WebView2 child processes count. The script then sampled every 2 s for 60 s:
  * CPU time per process;
  * private bytes and working set;
  * threads and handles.
* **Window on screen:** time from launch until Windows reports the app's main window.
* **Background service ready:** time until Portfifine's core writes its connection file (its
  local IPC server is up).
* **One app at a time:** only one app can control the deck at a time, so the other one was fully
  closed during each measurement.

The scripts are PowerShell built on `Get-Process` and `Win32_Process`. Results differ between
machines. The ratios between the two apps should hold.
