"""Generates the Portfifine icon in every size and place it is used.

* assets/portfifine.ico: the executables, installer, Start menu, taskbar and tray.
* assets/logo.png (512 px): README and anywhere else that needs a picture.
* crates/editor/assets/logo.png (128 px): the editor's title bar.
* installer/logo-*.bmp: the installer's page header, one per DPI scale (Inno picks the closest).
* installer/side-*.bmp: the tall picture on the installer's first and last pages.

The mark is a blue tile holding the D6's 5x3 grid of keys, one of them lit. At 32 px and below the
grid becomes 3x2 (2x2 at 16 px) on whole pixels: five keys across a 16 px icon would blur into a
stripe.

Run:  python tools/make_icon.py   (needs Pillow)
"""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
SS = 8  # supersampling factor

# Small sizes: (columns, rows, key px, gap px), chosen so the grid sits on whole pixels.
SMALL = {16: (2, 2, 4, 2), 20: (3, 2, 4, 1), 24: (3, 2, 4, 2), 32: (3, 2, 6, 2)}

TILE_TOP = (111, 157, 255)     # #6f9dff
TILE_BOTTOM = (52, 86, 224)    # #3456e0
DEVICE = (20, 34, 96, 120)     # deck body: deep blue, translucent
KEY = (255, 255, 255, 240)
LIT = (242, 163, 58, 255)      # #f2a33a, the app's orange


def gradient(size: int) -> Image.Image:
    """Diagonal blue gradient, lighter at the top left."""
    g = Image.new("RGB", (size, size))
    px = g.load()
    for y in range(size):
        for x in range(size):
            t = (x * 0.35 + y * 0.65) / (size - 1)
            px[x, y] = tuple(round(a + (b - a) * t) for a, b in zip(TILE_TOP, TILE_BOTTOM))
    return g


def draw(size: int) -> Image.Image:
    small = size <= 32
    s = size * SS
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))

    # Tile: rounded square with a small margin, like Windows 11 app icons.
    margin = round(s * (0.03 if small else 0.05))
    radius = round(s * 0.22)
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle([margin, margin, s - margin - 1, s - margin - 1], radius=radius, fill=255)
    tile = gradient(s // SS).resize((s, s), Image.BILINEAR).convert("RGBA")
    img.paste(tile, (0, 0), mask)

    # Soft light on the upper half.
    shine = Image.new("RGBA", (s, s), (255, 255, 255, 0))
    sd = ImageDraw.Draw(shine)
    for i in range(s // 2):
        a = round(34 * (1 - i / (s / 2)))
        sd.line([(0, margin + i), (s, margin + i)], fill=(255, 255, 255, a))
    img.alpha_composite(Image.composite(shine, Image.new("RGBA", (s, s), (0, 0, 0, 0)), mask))

    d = ImageDraw.Draw(img)
    if small:
        # Whole-pixel keys and gaps so the edges stay sharp.
        cols, rows, kp, gp = SMALL[size]
        lit = (0, cols - 1)
        key, gap = kp * SS, gp * SS
        grid_w = key * cols + gap * (cols - 1)
        grid_h = key * rows + gap * (rows - 1)
        x0 = ((size - grid_w // SS) // 2) * SS
        y0 = ((size - grid_h // SS) // 2) * SS
    else:
        cols, rows = 5, 3
        lit = (1, 3)
        inner = s - 2 * margin
        grid_w = inner * 0.74
        gap = grid_w * 0.06
        key = (grid_w - gap * (cols - 1)) / cols
        grid_h = key * rows + gap * (rows - 1)
        x0 = (s - grid_w) / 2
        y0 = (s - grid_h) / 2

    # Deck body behind the keys (too small to read at 16 px).
    pad = SS * (0 if size == 16 else 1) if small else key * 0.42
    body = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(body).rounded_rectangle(
        [x0 - pad, y0 - pad, x0 + grid_w + pad, y0 + grid_h + pad], radius=key * 0.55, fill=DEVICE
    )
    img.alpha_composite(body)

    # Glow under the lit key.
    r, c = lit
    lx = x0 + c * (key + gap)
    ly = y0 + r * (key + gap)
    if not small:
        glow = Image.new("RGBA", (s, s), (0, 0, 0, 0))
        ImageDraw.Draw(glow).rounded_rectangle([lx, ly, lx + key, ly + key], radius=key * 0.26, fill=LIT[:3] + (200,))
        img.alpha_composite(glow.filter(ImageFilter.GaussianBlur(key * 0.35)))

    for r in range(rows):
        for c in range(cols):
            kx = x0 + c * (key + gap)
            ky = y0 + r * (key + gap)
            d.rounded_rectangle(
                [kx, ky, kx + key - 1, ky + key - 1],
                radius=SS if small else key * 0.26,
                fill=LIT if (r, c) == lit else KEY,
            )

    # Box filter for small sizes: Lanczos rings around whole-pixel edges.
    return img.resize((size, size), Image.BOX if small else Image.LANCZOS)


def side(width: int, height: int) -> Image.Image:
    """Installer side picture: the tile's blue gradient, the icon and the name."""
    from PIL import ImageFont

    img = gradient(max(width, height)).resize((width, height), Image.BILINEAR).convert("RGBA")
    # A softer, darker wash so the white text reads well.
    img.alpha_composite(Image.new("RGBA", (width, height), (20, 30, 90, 40)))
    icon = draw(round(width * 0.62))
    img.alpha_composite(icon, ((width - icon.width) // 2, round(height * 0.30)))
    d = ImageDraw.Draw(img)
    try:
        font = ImageFont.truetype("segoeuib.ttf", round(width * 0.15))
    except OSError:
        font = ImageFont.load_default()
    text = "Portfifine"
    w = d.textlength(text, font=font)
    d.text(((width - w) / 2, round(height * 0.30) + icon.height + width * 0.08), text, font=font, fill=(255, 255, 255, 255))
    return img.convert("RGB")


def main() -> None:
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [draw(n) for n in sizes]
    ico = ROOT / "assets" / "portfifine.ico"
    frames[-1].save(ico, format="ICO", sizes=[(n, n) for n in sizes], append_images=frames[:-1])
    draw(512).save(ROOT / "assets" / "logo.png")
    draw(128).save(ROOT / "crates" / "editor" / "assets" / "logo.png")
    # Inno's header is white; 24-bit BMP has no alpha, so the logo sits on white.
    for n in (55, 69, 83, 110, 138):
        frame = draw(n)
        bmp = Image.new("RGB", frame.size, (255, 255, 255))
        bmp.paste(frame, mask=frame)
        bmp.save(ROOT / "installer" / f"logo-{n}.bmp")
    for w, h in ((164, 314), (246, 459), (328, 604)):
        side(w, h).save(ROOT / "installer" / f"side-{w}.bmp")
    print(ico)


if __name__ == "__main__":
    main()
