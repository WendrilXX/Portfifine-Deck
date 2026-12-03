"""Probe for the Fifine Control Deck (Mirabox/HotSpotek "Stream Dock" hardware).

Usage:
  python deck_probe.py info                 # read-only: list interfaces and HID report sizes
  python deck_probe.py test [--listen 90] [--size 85] [--rotate 180] [--keys 18]
                                            # wake the deck, paint numbered test images,
                                            # then log every key/knob event

Close the fifine Control Deck app before running "test" (it holds the device).
Everything is also written to probe_log.txt next to this script.
"""
import argparse
import ctypes
import io
import struct
import sys
import time
from ctypes import wintypes
from pathlib import Path

import hid
from PIL import Image, ImageDraw, ImageFont

VID, PID = 0x3142, 0x0060
VENDOR_USAGE_PAGE = 0xFFA0
LOG = Path(__file__).with_name("probe_log.txt")
_log_file = None


def log(*parts):
    line = " ".join(str(p) for p in parts)
    print(line, flush=True)
    if _log_file:
        _log_file.write(line + "\n")
        _log_file.flush()


# ---------- Windows HID caps (report sizes) ----------
class HIDP_CAPS(ctypes.Structure):
    _fields_ = [
        ("Usage", wintypes.USHORT),
        ("UsagePage", wintypes.USHORT),
        ("InputReportByteLength", wintypes.USHORT),
        ("OutputReportByteLength", wintypes.USHORT),
        ("FeatureReportByteLength", wintypes.USHORT),
        ("Reserved", wintypes.USHORT * 17),
        ("Rest", wintypes.USHORT * 10),
    ]


def hid_caps(path: bytes):
    k32, hiddll = ctypes.windll.kernel32, ctypes.windll.hid
    k32.CreateFileW.restype = wintypes.HANDLE
    h = k32.CreateFileW(path.decode(), 0, 3, None, 3, 0, None)
    if h in (None, wintypes.HANDLE(-1).value):
        return None
    try:
        pp = ctypes.c_void_p()
        if not hiddll.HidD_GetPreparsedData(wintypes.HANDLE(h), ctypes.byref(pp)):
            return None
        caps = HIDP_CAPS()
        hiddll.HidP_GetCaps(pp, ctypes.byref(caps))
        hiddll.HidD_FreePreparsedData(pp)
        return caps
    finally:
        k32.CloseHandle(wintypes.HANDLE(h))


def find_interfaces():
    return [d for d in hid.enumerate(VID, PID)]


def cmd_info():
    devs = find_interfaces()
    if not devs:
        log("Deck not found (VID 3142 PID 0060). Is it plugged in?")
        return
    for d in devs:
        caps = hid_caps(d["path"])
        log("-" * 60)
        log(f"interface={d['interface_number']} usage_page=0x{d['usage_page']:04X} usage=0x{d['usage']:04X}")
        log(f"manufacturer={d['manufacturer_string']!r} product={d['product_string']!r} serial={d['serial_number']!r}")
        log(f"release=0x{d['release_number']:04X}")
        if caps:
            log(f"report sizes: input={caps.InputReportByteLength} output={caps.OutputReportByteLength} "
                f"feature={caps.FeatureReportByteLength}")


# ---------- Mirabox-style protocol ----------
class Deck:
    def __init__(self):
        info = next((d for d in find_interfaces() if d["usage_page"] == VENDOR_USAGE_PAGE), None)
        if not info:
            raise SystemExit("Vendor interface (usage page 0xFFA0) not found.")
        caps = hid_caps(info["path"])
        self.out_len = caps.OutputReportByteLength if caps and caps.OutputReportByteLength else 513
        self.in_len = caps.InputReportByteLength if caps and caps.InputReportByteLength else 513
        log(f"Opening vendor interface, output report={self.out_len} bytes, input report={self.in_len} bytes")
        self.dev = hid.device()
        try:
            self.dev.open_path(info["path"])
        except OSError as e:
            raise SystemExit(f"Could not open the deck ({e}). Close the fifine Control Deck app and try again.")

    def write(self, payload: bytes):
        body = self.out_len - 1  # first byte is the report ID (0)
        pkt = b"\x00" + payload[:body].ljust(body, b"\x00")
        n = self.dev.write(pkt)
        if n < 0:
            log(f"  write failed: {self.dev.error()}")
        return n

    def crt(self, cmd: bytes):
        return self.write(b"CRT\x00\x00" + cmd)

    def wake(self):
        self.crt(b"DIS")

    def brightness(self, pct):
        self.crt(b"LIG\x00\x00" + bytes([pct]))

    def clear_all(self):
        self.crt(b"CLE\x00\x00\x00\xff")

    def flush(self):
        self.crt(b"STP")

    def keep_alive(self):
        self.crt(b"CONNECT")

    def set_image(self, key: int, jpg: bytes):
        self.crt(b"BAT" + struct.pack(">I", len(jpg)) + bytes([key]))
        body = self.out_len - 1
        for i in range(0, len(jpg), body):
            self.write(jpg[i:i + body])

    def read(self, timeout_ms=200):
        return bytes(self.dev.read(self.in_len, timeout_ms))


COLORS = ["#e53935", "#fb8c00", "#fdd835", "#43a047", "#1e88e5", "#8e24aa"]


def test_image(n: int, size: int, rotate: int) -> bytes:
    img = Image.new("RGB", (size, size), COLORS[(n - 1) % len(COLORS)])
    d = ImageDraw.Draw(img)
    try:
        font = ImageFont.truetype("arialbd.ttf", int(size * 0.5))
        small = ImageFont.truetype("arial.ttf", int(size * 0.16))
    except OSError:
        font = small = ImageFont.load_default()
    d.text((size / 2, size / 2), str(n), fill="white", font=font, anchor="mm")
    d.text((size / 2, size * 0.1), "TOPO", fill="black", font=small, anchor="mt")
    d.rectangle([0, 0, size * 0.15, size * 0.15], fill="white")  # marks the top-left corner
    if rotate:
        img = img.rotate(rotate, expand=True)
    buf = io.BytesIO()
    img.save(buf, "JPEG", quality=90)
    return buf.getvalue()


def cmd_test(args):
    deck = Deck()
    log("Waking deck, brightness 80%, clearing...")
    deck.wake()
    deck.brightness(80)
    deck.clear_all()
    deck.flush()
    time.sleep(0.3)

    log(f"Painting test images 1..{args.keys} ({args.size}px, rotate {args.rotate})")
    for k in range(1, args.keys + 1):
        deck.set_image(k, test_image(k, args.size, args.rotate))
    deck.flush()

    log(f"Listening for {args.listen}s. Press every key in order (top-left -> bottom-right), "
        "then turn/press any knobs.")
    end = time.time() + args.listen
    last_ka = time.time()
    while time.time() < end:
        data = deck.read(200)
        if data:
            hexs = data[:16].hex(" ")
            if data[:3] == b"ACK":
                log(f"[{time.strftime('%H:%M:%S')}] EVENT key/id=0x{data[9]:02X} ({data[9]}) "
                    f"state=0x{data[10]:02X}  raw: {hexs}")
            else:
                log(f"[{time.strftime('%H:%M:%S')}] RAW {hexs}")
        if time.time() - last_ka > 10:
            deck.keep_alive()
            last_ka = time.time()
    log("Done.")


def main():
    global _log_file
    p = argparse.ArgumentParser()
    p.add_argument("mode", choices=["info", "test"])
    p.add_argument("--listen", type=int, default=90)
    p.add_argument("--size", type=int, default=85)
    p.add_argument("--rotate", type=int, default=180)
    p.add_argument("--keys", type=int, default=18)
    args = p.parse_args()
    _log_file = LOG.open("a", encoding="utf-8")
    log(f"===== {time.strftime('%Y-%m-%d %H:%M:%S')} mode={args.mode} =====")
    cmd_info() if args.mode == "info" else cmd_test(args)


if __name__ == "__main__":
    sys.exit(main())
