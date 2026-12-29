"""Draws assets/positron.ico and assets/positron-high.ico.

The mark is a plus sign, the positron's charge, inside an open orbit.
Run from the project folder: python tools/make_icon.py
"""
import math
import struct
import zlib

SIZES = [16, 20, 24, 32, 40, 48, 64, 256]


def rounded_box(x, y, w, h, r):
    dx, dy = abs(x) - w + r, abs(y) - h + r
    return math.hypot(max(dx, 0), max(dy, 0)) + min(max(dx, dy), 0) - r


def pixel(x, y, size, color):
    """Colour and coverage at a point in a -1..1 square."""
    aa = 2.0 / size
    small = size <= 24
    disc = math.hypot(x, y) - 0.97
    arm, thick = (0.56, 0.16) if small else (0.46, 0.12)
    plus = min(rounded_box(x, y, arm, thick, 0.05), rounded_box(x, y, thick, arm, 0.05))
    marks = plus
    if not small:
        ring = abs(math.hypot(x, y) - 0.72) - 0.045
        angle = math.degrees(math.atan2(-y, x)) % 360
        if 20 < angle < 70:
            ring = 1.0
        dot = math.hypot(x - 0.72 * math.cos(math.radians(45)), y + 0.72 * math.sin(math.radians(45))) - 0.12
        marks = min(plus, ring, dot)
    cover = lambda d: min(max(0.5 - d / aa, 0.0), 1.0)
    base, mark = cover(disc), cover(marks)
    rgb = [c + (255 - c) * mark for c in color]
    return [round(v) for v in rgb] + [round(255 * base)]


def image(size, color):
    rows = []
    for j in range(size):
        rows.append([pixel((i + 0.5) / size * 2 - 1, (j + 0.5) / size * 2 - 1, size, color) for i in range(size)])
    if size == 256:
        raw = b"".join(b"\0" + bytes(v for p in row for v in p) for row in rows)
        chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
        header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
        return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    pixels = b"".join(bytes([b, g, r, a]) for row in reversed(rows) for r, g, b, a in row)
    mask = b"\0" * (((size + 31) // 32) * 4 * size)
    return struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, len(pixels), 0, 0, 0, 0) + pixels + mask


def save(path, color):
    images = [image(s, color) for s in SIZES]
    offset = 6 + 16 * len(images)
    header = struct.pack("<HHH", 0, 1, len(images))
    for size, data in zip(SIZES, images):
        header += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    with open(path, "wb") as f:
        f.write(header + b"".join(images))


save("assets/positron.ico", (0x1F, 0x5F, 0xD0))
save("assets/positron-high.ico", (0xC2, 0x4A, 0x0C))
