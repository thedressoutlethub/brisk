#!/usr/bin/env python3
"""Generates Brisk's icons and installer artwork. Run from the repo root: python3 scripts/make-brand-assets.py

Everything is drawn at high resolution and downsampled, so small sizes stay crisp.
Outputs: crates/app/icons/*, crates/app/installer/*.bmp, ui/logo.svg
"""
from PIL import Image, ImageDraw, ImageFilter, ImageFont
import os

ICONS = "crates/app/icons"
INSTALLER = "crates/app/installer"
os.makedirs(ICONS, exist_ok=True)
os.makedirs(INSTALLER, exist_ok=True)

TOP, BOTTOM = (112, 48, 224), (40, 12, 90)       # violet -> deep indigo
BOLT_A, BOLT_B = (255, 246, 190), (255, 176, 0)   # warm white -> amber
BOLT = [(0.585, 0.12), (0.255, 0.545), (0.47, 0.545), (0.395, 0.88), (0.745, 0.43), (0.525, 0.43)]


def gradient(size, c1, c2, diagonal=True):
    w, h = size
    g = Image.new("RGB", size)
    px = g.load()
    for y in range(h):
        for x in range(w):
            t = ((x / w) * 0.35 + (y / h) * 0.65) if diagonal else y / h
            px[x, y] = tuple(int(c1[i] + (c2[i] - c1[i]) * t) for i in range(3))
    return g


def icon(size=1024):
    """Rounded-square app icon with a lightning bolt."""
    s = size
    base = gradient((s, s), TOP, BOTTOM).convert("RGBA")
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, s - 1, s - 1], radius=int(s * 0.225), fill=255)
    # soft top highlight
    hi = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(hi).ellipse([-s * 0.2, -s * 0.55, s * 1.2, s * 0.45], fill=(255, 255, 255, 38))
    base = Image.alpha_composite(base, hi)
    # bolt shadow, then bolt with a vertical gradient
    pts = [(x * s, y * s) for x, y in BOLT]
    sh = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(sh).polygon([(x + s * 0.012, y + s * 0.022) for x, y in pts], fill=(10, 0, 30, 140))
    base = Image.alpha_composite(base, sh.filter(ImageFilter.GaussianBlur(s * 0.018)))
    bm = Image.new("L", (s, s), 0)
    ImageDraw.Draw(bm).polygon(pts, fill=255)
    bolt = gradient((s, s), BOLT_A, BOLT_B, diagonal=False).convert("RGBA")
    base.paste(bolt, (0, 0), bm)
    out = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    out.paste(base, (0, 0), mask)
    return out


def scaled(img, n):
    return img.resize((n, n), Image.LANCZOS)


master = icon(1024)
scaled(master, 512).save(f"{ICONS}/icon.png")
scaled(master, 128).save(f"{ICONS}/128x128.png")
scaled(master, 256).save(f"{ICONS}/128x128@2x.png")
scaled(master, 32).save(f"{ICONS}/32x32.png")
scaled(master, 32).save(f"{ICONS}/tray.png")
master.save(f"{ICONS}/icon.ico", sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)])

unread = scaled(master, 64)
d = ImageDraw.Draw(unread)
d.ellipse([36, 0, 63, 27], fill=(255, 255, 255, 255))
d.ellipse([40, 4, 59, 23], fill=(224, 30, 90, 255))
unread.resize((32, 32), Image.LANCZOS).save(f"{ICONS}/tray-unread.png")

FONT_B = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
f = lambda p, n: ImageFont.truetype(p, n)


def sidebar():
    """Welcome/finish page artwork, 164x314 (drawn at 4x)."""
    k = 4
    w, h = 164 * k, 314 * k
    img = gradient((w, h), (96, 36, 200), (30, 8, 70), diagonal=False).convert("RGBA")
    deco = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    dd = ImageDraw.Draw(deco)
    dd.ellipse([-w * 0.5, h * 0.62, w * 1.4, h * 1.35], fill=(255, 255, 255, 18))
    dd.ellipse([w * 0.2, -h * 0.2, w * 1.5, h * 0.3], fill=(255, 255, 255, 14))
    img = Image.alpha_composite(img, deco)
    ic = scaled(master, 92 * k)
    sh = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    sh.paste(Image.new("RGBA", ic.size, (0, 0, 0, 110)), (36 * k, 52 * k + 4 * k), ic.split()[3])
    img = Image.alpha_composite(img, sh.filter(ImageFilter.GaussianBlur(5 * k)))
    img.alpha_composite(ic, (36 * k, 52 * k))
    d = ImageDraw.Draw(img)
    d.text((w / 2, 178 * k), "Brisk", font=f(FONT_B, 30 * k), fill=(255, 255, 255, 255), anchor="mm")
    d.text((w / 2, 204 * k), "Fast, light Slack", font=f(FONT, 11 * k), fill=(224, 208, 255, 255), anchor="mm")
    d.text((w / 2, 220 * k), "for Windows", font=f(FONT, 11 * k), fill=(224, 208, 255, 255), anchor="mm")
    for i, label in enumerate(["Starts in a second", "Uses far less memory", "Removes cleanly"]):
        y = 262 * k + i * 15 * k
        d.text((18 * k, y), "✓", font=f(FONT_B, 10 * k), fill=(255, 200, 40, 255), anchor="lm")
        d.text((32 * k, y), label, font=f(FONT, 9 * k), fill=(236, 226, 255, 255), anchor="lm")
    return img.convert("RGB").resize((164, 314), Image.LANCZOS)


def header():
    """Page header artwork, 150x57, on a white strip."""
    k = 4
    w, h = 150 * k, 57 * k
    img = Image.new("RGB", (w, h), (255, 255, 255))
    ic = scaled(master, 38 * k)
    img.paste(ic, (12 * k, 9 * k), ic.split()[3])
    d = ImageDraw.Draw(img)
    d.text((58 * k, 28 * k), "Brisk", font=f(FONT_B, 21 * k), fill=(60, 22, 130), anchor="lm")
    return img.resize((150, 57), Image.LANCZOS)


sidebar().save(f"{INSTALLER}/sidebar.bmp")
header().save(f"{INSTALLER}/header.bmp")

# the same mark as an SVG for the in-app onboarding
with open("ui/logo.svg", "w") as fh:
    pts = " ".join(f"{x*100:.1f},{y*100:.1f}" for x, y in BOLT)
    fh.write(f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" role="img" aria-label="Brisk">
<defs><linearGradient id="bg" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#7030e0"/><stop offset="1" stop-color="#280c5a"/></linearGradient>
<linearGradient id="bolt" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff6be"/><stop offset="1" stop-color="#ffb000"/></linearGradient></defs>
<rect width="100" height="100" rx="22.5" fill="url(#bg)"/><polygon points="{pts}" fill="url(#bolt)"/></svg>
''')
print("ok")
