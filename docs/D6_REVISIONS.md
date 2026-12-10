# D6 hardware revisions

The D6 name covers at least two USB product IDs. Checking only `3142:0060` makes
Portfifine report "deck not found" for the older `3142:0007`, even though Windows
enumerates its vendor HID interface correctly. Changing the ID alone is insufficient:
the devices use different output packet sizes.

## Parameters

| Parameter | PID 0007 | PID 0060 |
|---|---|---|
| Vendor ID | 3142 | 3142 |
| HID usage page / usage | FFA0 / 1 | FFA0 / 1 |
| Output payload | 512 bytes | 1024 bytes |
| Windows output report, including report ID 0 | 513 bytes | 1025 bytes |
| Input payload | 512 bytes | 512 bytes |
| Encoded JPEG | 100×100 | 128×128, unchanged |
| Rotation | 180° | 180°, unchanged |
| Horizontal correction | none | 7 px, unchanged |

The 0007 packet size was read from the connected device's HID report descriptor:
8-bit output fields with counts 1 and 511, totaling 512 bytes, with no numbered
report ID. The Windows HID API still requires the leading zero byte on writes.
Commands and JPEG chunks must use the same per-device payload size; leaving the
image chunk size at 1024 would send incomplete/misaligned images on 0007.

The 100×100 key-image canvas matches the installed FIFINE Control Deck application's
`Utilities::getDeviceSize("D6")` result. The independently hardware-tested
[Companion D6 definition](https://github.com/Lyagva/companion-surface-mirabox-stream-dock/blob/b79976bb0101cabbe80c0e1654123444685db888/src/models/Fifine-D6.ts)
also uses 100×100 for PID 0007. The final format displayed numbered tiles 1–15 on
the tested device and was checked by camera. This is the **per-key image canvas,
not the resolution of the entire LCD panel**. The 7 px correction was measured
upstream on 0060 and is not applied to 0007 without evidence that it needs it.

The renderer continues to generate canonical 128 px artwork. The selected revision
is carried through both still-image and animation encoding. Existing encoding helpers
retain the 0060 format, and `Deck::set_key_image` selects the connected device's format.
Unrelated FIFINE devices such as the A008 microphone are not matched.

## Hardware verification

Tested on Windows on December 9, 2026 with PID 0007, firmware `V2.D6.00.002`:

- The read-only discovery probe reproduced "not found" before the change and opened
  the same connected deck after the change.
- Numbered tiles 1–15 displayed on the deck; pressing a key changed its tile to green
  and releasing it restored blue. The user confirmed the display and a quick response.
- Real press and release reports were captured, including a held key and rapid repeat
  presses. This was a subset of keys, not an exhaustive 15-key or multi-key test.
- The main release application connected as Rev1, read the firmware version and showed
  the connected deck in its GPUI editor.

No 0060 device was available for a new hardware test. Its previous parameters are
preserved, and unit tests cover both revisions' report boundaries and JPEG dimensions.
Rotation settings, animated GIFs, unplug/replug, multiple decks, plugins and application
integrations have not been retested on 0007.

## Adding a new revision

Revisions live in one table, `SPECS` in `crates/deck/src/lib.rs`. A new D6 variant is one row:
USB product id, a name for the editor, the output payload (read it from the HID report
descriptor with `d6_probe`), the image size, the horizontal correction and whether native side
RGB control has been verified. Leave `side_rgb` false until its packet is tested on the hardware.
Device discovery,
packet sizes, image encoding and the model line in the editor all follow from that row, and a
unit test checks the table for duplicate ids and values the driver cannot use.

A deck with Fifine's vendor id and the control interface (usage page `FFA0`, usage 1) whose
product id is **not** in the table is not used, but it is no longer reported as "searching": the
editor's Deck page says a deck with that id was found and asks for an issue with the id and the
`d6_probe` output.

## Reproduce the checks

Close the core, the vendor app and any other deck controller before running a probe.

```powershell
cargo test --workspace --locked
cargo clippy -p deck --all-targets --locked -- -D warnings
cargo build --release --workspace --locked
cargo run -p deck --example d6_probe --locked
cargo run -p deck --example d6_probe --locked -- --writes 100
cargo run -p deck --example d6_probe --locked -- --feedback 60
```

Without arguments, `d6_probe` only enumerates devices, reads the report descriptor and
opens the supported deck. `--writes` and `--feedback` wake it, change brightness and
replace its temporary key images; they do not save profiles or run assigned actions.
Use Ctrl+C to stop early. A feedback session with no presses exits with an error.

## Timing scope

During manual feedback testing, most captured host-report-receipt to JPEG+STP submission
times were 6.7–7.5 ms, with one observed 81.613 ms sample. A separate 100-update write-only
test with a 20 ms pause between iterations gave p50 67.953 ms, p95 94.001 ms and maximum
126.701 ms. These are different workloads; the numbers do not establish an improvement
between software versions. The long interactive test was stopped after gathering samples.

Timing begins **after** the host receives a report and ends when the HID writes return.
It excludes physical key scanning, USB input delivery and the panel's visible refresh,
and does not measure execution of actions in the main application's engine. The device
does not provide a display-completion acknowledgement. There was no latency comparison
against the vendor application; these figures are diagnostic observations, not an
end-to-end latency claim or a performance guarantee.
