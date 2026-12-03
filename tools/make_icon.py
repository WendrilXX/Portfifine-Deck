"""Generates assets/portfifine.ico: a mini AmpliGame D6 (dark body, 3x5 coloured keys).

Run:  python tools/make_icon.py   (needs Pillow)
"""
from pathlib import Path

from PIL import Image, ImageDraw

SIZE = 256
BODY = (23, 25, 30, 255)
EDGE = (42, 46, 54, 255)
COLORS = [(91, 140, 255, 255), (62, 207, 142, 255), (242, 163, 58, 255)]


def draw() -> Image.Image:
    img = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    pad = 8
    top, bottom = 40, SIZE - 40
    d.rounded_rectangle([pad, top, SIZE - pad, bottom], radius=34, fill=BODY, outline=EDGE, width=6)
    cols, rows = 5, 3
    inner_l, inner_r = pad + 22, SIZE - pad - 22
    inner_t, inner_b = top + 22, bottom - 22
    gap = 10
    kw = (inner_r - inner_l - gap * (cols - 1)) / cols
    kh = (inner_b - inner_t - gap * (rows - 1)) / rows
    for r in range(rows):
        for c in range(cols):
            x0 = inner_l + c * (kw + gap)
            y0 = inner_t + r * (kh + gap)
            d.rounded_rectangle([x0, y0, x0 + kw, y0 + kh], radius=8, fill=COLORS[(r + c) % 3])
    return img


def main() -> None:
    out = Path(__file__).resolve().parent.parent / "assets" / "portfifine.ico"
    out.parent.mkdir(parents=True, exist_ok=True)
    draw().save(out, sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    print(out)


if __name__ == "__main__":
    main()
