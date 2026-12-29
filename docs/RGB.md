# Side RGB: follow the Windows accent

System → Deck → RGB lighting offers an optional **Sync RGB with Windows** setting.
It gives the side strip a consistent desktop colour without a separate lighting plugin.
The setting is off by default, including when an existing library is loaded.

## Setup and hardware scope

Verified on:
- AmpliGame D6 revision 1, USB `3142:0007`, firmware `V2.D6.00.002`
- AmpliGame D6 revision 2, USB `3142:0060`, firmware `V3.D6.1.009`

1. Double-press the rear RGB button to enter PC lighting mode.
2. Enable **Sync RGB with Windows** in Portfifine.

Two distinct quick presses are required. Holding the button turns the strip on/off;
a single short press selects a built-in effect. Colours from the host are ignored outside
PC lighting mode. The rear-button step may be needed again after power is removed.
After reconnecting, double-press the rear button and change the Windows accent to check
that the strip follows it. To reapply the current colour without changing it, toggle sync off and on.

Disabling the setting stops colour writes and releases both Windows subscriptions.
It leaves the last colour on the strip. Use the rear RGB button to return to built-in effects;
Portfifine does not restore the previous built-in animation.

The editor only shows the option while a deck with this capability is connected.

The capability lives in the driver's revision table and is enabled for both revision 1 (`3142:0007`) and revision 2 (`3142:0060`). Its LCD operation is unchanged.

## Implementation

`Library.sync_rgb_with_windows` uses a serde default of false. The editor sends
`Edit::SetRgbSync`; the engine persists it and emits `Output::RgbSync` on startup, changes,
reset and backup restoration. `services` forwards that to the device thread, including while
the device is disconnected, so reconnecting applies the saved preference.

`portfifine::device::rgb::WindowsAccentSync` owns the Windows Runtime apartment, `UISettings`,
the `ColorValuesChanged` subscription and the colour send state. Its callback only sets an
atomic dirty flag. The device thread reads `GetColorValue(UIColorType::Accent)` initially and
after a notification. We observed the core miss a `ColorValuesChanged` event even while
a separate `UISettings` instance reported the new accent. As a fallback,
`RegNotifyChangeKeyValue` watches `HKCU\Software\Microsoft\Windows\DWM`
with notification-only access. The device loop checks a nonblocking event and re-reads the
WinRT accent once, 250 ms after the last write. It never reads registry values. An unchanged
colour causes no extra RGB writes. If the watch is unavailable, WinRT keeps working on its own.
Disabling sync or disconnecting the deck cancels pending work and releases both subscriptions.
Reconnecting creates fresh state.

For reliable application on the tested device, each changed accent is reapplied at most every
50 ms for 250 ms. These are identical steady-colour frames, not a flash. An unchanged notification
does not restart this burst. After settling there is no RGB USB traffic. A failed colour read
keeps the previous colour, and a failed HID write is not cached as successful.

The device thread serializes RGB writes after the complete LCD batch and its existing single
`STP`. This feature adds no JPEGs, intermediate image commits, key-press feedback, sleeps, or
worker thread. The existing HID loop services the short reapplication deadline. Runtime
initialization and uninitialization stay balanced on that same thread.

## Verified packet

On PID `0007`, the output report is 513 bytes including the zero report ID:

```text
00 | 43 52 54 | 41 64 12 | R G B × 18 | zero padding to 513 bytes
     C  R  T
```

Unlike LCD commands, there are no two NUL bytes after `CRT`. The payload has 60 bytes before
padding. The header and 18 RGB triplets reproduce the official plugin; they are not an
independent measurement of the number of physical LEDs. Persistent blue → green changes and
a uniform cyan around the whole strip were confirmed on the physical revision-1 device.

The driver checks the revision capability before accepting a colour. Tests cover framing,
opt-in compatibility, persistence and reset/restore dispatch, unsupported/disabled operation,
bounded retries, unchanged notifications and reconnect state.

Read-only diagnostic (30 seconds, no HID access or Windows setting changes):

```powershell
cargo run -p portfifine --example windows_accent --locked
```

## References

- [FIFINE manual: RGB / Plugin Control](https://m.media-amazon.com/images/I/B10SRIOVtDL.pdf).
- The official RGB Control plugin (`com.mirabox.streamdock.lampControlD6`, from the vendor's
  plugin store), which emits `[65, 100, 18, ...RGB]` through `lampControlD6`.
- [UISettings.GetColorValue](https://learn.microsoft.com/en-us/uwp/api/windows.ui.viewmanagement.uisettings.getcolorvalue)
  and [ColorValuesChanged](https://learn.microsoft.com/en-us/uwp/api/windows.ui.viewmanagement.uisettings.colorvalueschanged).
