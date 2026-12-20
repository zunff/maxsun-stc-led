"""Generate the stc-led fan/RGB-ring application icon.

Requires Pillow and numpy. Run from this directory:
    python generate_icon.py
Outputs: stc-led.ico (multi-size Windows icon) and stc-led.png (256px preview).
"""
from __future__ import annotations

import math
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

S = 1024
C = S / 2


def smoothstep(edge0: float, edge1: float, x: np.ndarray) -> np.ndarray:
    t = np.clip((x - edge0) / (edge1 - edge0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def make_icon() -> Image.Image:
    y, x = np.mgrid[0:S, 0:S].astype(np.float32)

    # Dark navy rounded-square background with a soft central lift.
    r = np.sqrt((x - C) ** 2 + (y - C) ** 2)
    lift = np.clip(1.0 - r / (S * 0.72), 0.0, 1.0)
    base = np.zeros((S, S, 3), dtype=np.float32)
    base[..., 0] = 7 + 18 * lift
    base[..., 1] = 14 + 28 * lift
    base[..., 2] = 30 + 50 * lift

    rounded = Image.new("L", (S, S), 0)
    ImageDraw.Draw(rounded).rounded_rectangle(
        (40, 40, S - 40, S - 40), radius=210, fill=255
    )
    background = Image.fromarray(np.uint8(np.clip(base, 0, 255)), "RGB").convert("RGBA")
    background.putalpha(rounded)

    # RGB LED ring: a rainbow ring around the fan plus a soft glow.
    angle = np.arctan2(y - C, x - C)
    ring_band = smoothstep(305, 330, r) * (1.0 - smoothstep(370, 398, r))
    ring_rgb = np.zeros((S, S, 3), dtype=np.float32)
    ring_rgb[..., 0] = 0.35 + 0.65 * (0.5 + 0.5 * np.cos(angle))
    ring_rgb[..., 1] = 0.35 + 0.65 * (0.5 + 0.5 * np.cos(angle - 2.0 * math.pi / 3.0))
    ring_rgb[..., 2] = 0.35 + 0.65 * (0.5 + 0.5 * np.cos(angle - 4.0 * math.pi / 3.0))
    ring_rgb *= 0.9
    ring_alpha = np.uint8(np.clip(ring_band * 255, 0, 255))
    ring = Image.fromarray(
        np.dstack([np.uint8(ring_rgb * 255), ring_alpha]), "RGBA"
    )

    glow = ring.filter(ImageFilter.GaussianBlur(46))
    # Brighten the glow a little without making it opaque.
    glow_alpha = glow.getchannel("A").point(lambda a: int(min(255, a * 1.55)))
    glow.putalpha(glow_alpha)

    canvas = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    canvas.alpha_composite(background)
    canvas.alpha_composite(glow)
    canvas.alpha_composite(ring)

    # Fan blades: seven swept, rounded-ish petals.
    blades = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    draw = ImageDraw.Draw(blades)
    blade_count = 7
    r0, r1 = 112.0, 288.0
    for k in range(blade_count):
        base_angle = 2.0 * math.pi * k / blade_count - math.pi / 2.0
        pts = []
        steps = 28
        for i in range(steps + 1):
            t = i / steps
            rr = r0 + (r1 - r0) * t
            theta = base_angle + 0.58 * t
            width = 0.105 + 0.245 * t
            pts.append((C + rr * math.cos(theta - width), C + rr * math.sin(theta - width)))
        for i in range(steps, -1, -1):
            t = i / steps
            rr = r0 + (r1 - r0) * t
            theta = base_angle + 0.58 * t
            width = 0.105 + 0.245 * t
            pts.append((C + rr * math.cos(theta + width), C + rr * math.sin(theta + width)))
        # subtle drop shadow then the blade itself
        draw.polygon([(px + 7, py + 10) for px, py in pts], fill=(0, 0, 0, 120))
        draw.polygon(pts, fill=(213, 229, 249, 255))
        draw.line(pts + [pts[0]], fill=(116, 150, 191, 255), width=5, joint="curve")

    canvas.alpha_composite(blades)

    # Hub.
    draw = ImageDraw.Draw(canvas)
    draw.ellipse((C - 128, C - 128, C + 128, C + 128), fill=(7, 16, 31, 255))
    draw.ellipse(
        (C - 116, C - 116, C + 116, C + 116),
        outline=(78, 143, 224, 255),
        width=12,
    )
    draw.ellipse((C - 76, C - 76, C + 76, C + 76), fill=(25, 45, 74, 255))
    draw.ellipse(
        (C - 60, C - 60, C + 60, C + 60),
        fill=(228, 241, 255, 255),
    )
    # Small RGB accent in the hub.
    for i, col in enumerate(((255, 79, 110, 255), (81, 232, 140, 255), (90, 170, 255, 255))):
        ang = -math.pi / 2 + i * 2 * math.pi / 3
        hx, hy = C + 29 * math.cos(ang), C + 29 * math.sin(ang)
        draw.ellipse((hx - 11, hy - 11, hx + 11, hy + 11), fill=col)

    # Keep the rounded-square silhouette crisp.
    final_mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(final_mask).rounded_rectangle(
        (40, 40, S - 40, S - 40), radius=210, fill=255
    )
    canvas.putalpha(Image.composite(canvas.getchannel("A"), Image.new("L", (S, S), 0), final_mask))
    return canvas


def main() -> None:
    here = Path(__file__).resolve().parent
    icon = make_icon()
    icon.resize((256, 256), Image.Resampling.LANCZOS).save(here / "stc-led.png")
    (here / "stc-led-256.rgba").write_bytes(
        icon.resize((256, 256), Image.Resampling.LANCZOS).convert("RGBA").tobytes()
    )
    (here / "stc-led-32.rgba").write_bytes(
        icon.resize((32, 32), Image.Resampling.LANCZOS).convert("RGBA").tobytes()
    )
    icon.save(
        here / "stc-led.ico",
        format="ICO",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    print(f"wrote {here / 'stc-led.ico'} and {here / 'stc-led.png'}")


if __name__ == "__main__":
    main()
