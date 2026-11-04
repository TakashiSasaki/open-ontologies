#!/usr/bin/env python3
"""Generate the landing page's PNG icons using only the Python standard library."""
import math
from pathlib import Path
import struct
import zlib

DEST = Path(__file__).resolve().parents[1] / "web" / "icons"
DEST.mkdir(exist_ok=True)
BG, LINE, LIGHT, ACCENT = (22, 61, 56), (163, 200, 173), (247, 246, 239), (222, 170, 140)


def chunk(kind, data):
    return struct.pack("!I", len(data)) + kind + data + struct.pack("!I", zlib.crc32(kind + data) & 0xFFFFFFFF)


def icon(size, filename):
    points = [(147, 193), (319, 147), (365, 319), (193, 365)]
    raw = bytearray()
    for y in range(size):
        raw.append(0)
        for x in range(size):
            colors = []
            for dx, dy in ((.25, .25), (.75, .25), (.25, .75), (.75, .75)):
                px, py = (x + dx) * 512 / size, (y + dy) * 512 / size
                color = BG
                for i, (ax, ay) in enumerate(points):
                    bx, by = points[(i + 1) % len(points)]
                    t = max(0, min(1, ((px - ax) * (bx - ax) + (py - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2)))
                    if math.hypot(px - ax - t * (bx - ax), py - ay - t * (by - ay)) <= 9:
                        color = LINE
                for i, (cx, cy) in enumerate(points):
                    if math.hypot(px - cx, py - cy) <= 37:
                        color = ACCENT if i == 3 else LIGHT
                colors.append(color)
            raw.extend(round(sum(c[i] for c in colors) / 4) for i in range(3))
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack("!2I5B", size, size, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b"")
    (DEST / filename).write_bytes(data)


for pixels, name in ((192, "icon-192.png"), (512, "icon-512.png"), (512, "icon-maskable-512.png"), (180, "apple-touch-icon.png")):
    icon(pixels, name)
