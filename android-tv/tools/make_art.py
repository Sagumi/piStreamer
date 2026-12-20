#!/usr/bin/env python3
"""Draws the launcher icons and the Android TV banner (the PiStream mark + name).

Run from android-tv/:  python3 tools/make_art.py   (needs Pillow)
"""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

RES = Path(__file__).resolve().parent.parent / "app/src/main/res"
BG, ACCENT, MARK, TEXT = (15, 17, 21), (229, 160, 13), (17, 17, 17), (232, 232, 234)
FONTS = ["/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"]
SS = 4  # draw big, then downsample, for smooth edges


def mark(size):
    """The logo: rounded amber square with a dark play triangle with rounded corners."""
    s = size * SS
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    u = s / 32  # the web logo's 32-unit grid
    d.rounded_rectangle([0, 0, s - 1, s - 1], radius=8 * u, fill=ACCENT)
    tri = [(13.1 * u, 10.2 * u), (13.1 * u, 21.8 * u), (23.0 * u, 16 * u)]
    d.polygon(tri, fill=MARK)
    d.line(tri + [tri[0]], fill=MARK, width=round(2.2 * u), joint="curve")
    for x, y in tri:  # round the corners
        r = 1.1 * u
        d.ellipse([x - r, y - r, x + r, y + r], fill=MARK)
    return img.resize((size, size), Image.LANCZOS)


def font(px):
    for f in FONTS:
        if Path(f).exists():
            return ImageFont.truetype(f, px)
    return ImageFont.load_default()


def banner(w=640, h=360):
    """Android TV home-screen banner (320x180dp, drawn at xhdpi)."""
    s = SS
    img = Image.new("RGBA", (w * s, h * s), BG + (255,))
    logo = mark(120 * s)
    f = font(78 * s)
    text = "PiStream"
    tw = ImageDraw.Draw(img).textlength(text, font=f)
    gap = 22 * s
    total = logo.width + gap + tw
    x = (img.width - total) / 2
    img.alpha_composite(logo, (int(x), (img.height - logo.height) // 2))
    d = ImageDraw.Draw(img)
    asc, desc = f.getmetrics()
    d.text((x + logo.width + gap, img.height / 2 - (asc - desc) / 2 - desc / 2), text, font=f, fill=TEXT)
    return img.resize((w, h), Image.LANCZOS)


def main():
    for folder, px in {"mdpi": 48, "hdpi": 72, "xhdpi": 96, "xxhdpi": 144, "xxxhdpi": 192}.items():
        out = RES / f"mipmap-{folder}"
        out.mkdir(parents=True, exist_ok=True)
        icon = Image.new("RGBA", (px, px), (0, 0, 0, 0))
        m = mark(round(px * 0.84))
        icon.alpha_composite(m, ((px - m.width) // 2,) * 2)
        icon.save(out / "ic_launcher.png")
    out = RES / "drawable-xhdpi"
    out.mkdir(parents=True, exist_ok=True)
    banner().convert("RGB").save(out / "banner.png")
    print("wrote icons and banner under", RES)


if __name__ == "__main__":
    main()
