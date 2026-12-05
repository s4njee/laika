#!/usr/bin/env python3
"""Build assets/AppIcon.icns from logo.jpg. Needs Pillow, numpy and macOS iconutil.

The logo is a dark rounded square on white. This cuts the white away, then
places the square on Apple's icon grid: an 824 px body centred on a 1024 px
transparent canvas.
"""
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
CANVAS, BODY = 1024, 824
BAND = 3  # px either side of the logo's edge that get rebuilt


def cut_out(logo: Image.Image) -> Image.Image:
    rgb = np.asarray(logo.convert("RGB")).astype(np.float32)
    lum = rgb.mean(axis=2)

    # White reachable from a corner is outside; the blades are light but enclosed.
    # (Copied because fromarray's image is read-only and floodfill needs to write.)
    bw = Image.fromarray(np.where(lum > 128, 255, 0).astype(np.uint8)).copy()
    ImageDraw.floodfill(bw, (0, 0), 128)
    inside = Image.fromarray(np.where(np.asarray(bw) == 128, 0, 255).astype(np.uint8))
    size = 2 * BAND + 1
    core = np.asarray(inside.filter(ImageFilter.MinFilter(size))) > 0
    reach = np.asarray(inside.filter(ImageFilter.MaxFilter(size))) > 0

    # Edge pixels are the logo's colour mixed with white. Grow the core's colour
    # outwards over them, then read coverage back out of how white each one is.
    fill, known = rgb.copy(), core.copy()
    for _ in range(2 * BAND + 2):
        total = np.zeros_like(fill)
        count = np.zeros(known.shape, np.float32)
        for dy in (-1, 0, 1):
            for dx in (-1, 0, 1):
                k = np.roll(known, (dy, dx), (0, 1))
                total += np.roll(fill, (dy, dx), (0, 1)) * k[..., None]
                count += k
        grow = ~known & (count > 0)
        fill[grow] = total[grow] / count[grow][:, None]
        known |= grow

    alpha = np.clip((255 - lum) / np.maximum(255 - fill.mean(axis=2), 1), 0, 1)
    alpha = np.where(core, 1, np.where(reach, alpha, 0))
    rgba = np.dstack([fill, alpha * 255]).round().astype(np.uint8)

    ys, xs = np.where(alpha > 0.5)
    side = max(xs.max() - xs.min(), ys.max() - ys.min()) + 1
    left = (xs.min() + xs.max() + 1 - side) // 2
    top = (ys.min() + ys.max() + 1 - side) // 2
    return Image.fromarray(rgba).crop((left, top, left + side, top + side))


def resize(img: Image.Image, px: int) -> Image.Image:
    # Premultiplied, so transparent pixels don't bleed their colour into the edge.
    return img.convert("RGBa").resize((px, px), Image.LANCZOS).convert("RGBA")


def main() -> None:
    body = resize(cut_out(Image.open(ROOT / "logo.jpg")), BODY)
    master = Image.new("RGBA", (CANVAS, CANVAS))
    master.paste(body, ((CANVAS - BODY) // 2,) * 2)

    out = ROOT / "assets" / "AppIcon.icns"
    with tempfile.TemporaryDirectory() as tmp:
        iconset = Path(tmp) / "AppIcon.iconset"
        iconset.mkdir()
        for pt in (16, 32, 128, 256, 512):
            resize(master, pt).save(iconset / f"icon_{pt}x{pt}.png")
            resize(master, pt * 2).save(iconset / f"icon_{pt}x{pt}@2x.png")
        subprocess.run(["iconutil", "-c", "icns", "-o", out, iconset], check=True)
    if len(sys.argv) > 1:
        master.save(sys.argv[1])
    print(out)


if __name__ == "__main__":
    main()
