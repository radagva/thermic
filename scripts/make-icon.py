#!/usr/bin/env python3
"""Render the rgvaterm app icon (1024x1024 PNG) with no dependencies.

Flat dark tile, a `>_` prompt in the accent color, and a small amber dot
(an agent asking for input). Shapes are signed-distance fields, so edges
are anti-aliased.

usage: make-icon.py OUT.png
"""
import math
import struct
import sys
import zlib

S = 1024
BG_TOP = (0x1c, 0x1d, 0x1f)
BG_BOT = (0x12, 0x13, 0x14)
EDGE = (0x33, 0x35, 0x36)
ACCENT = (0x39, 0x94, 0xBC)
FG = (0xBB, 0xBE, 0xBF)
ASK = (0xCD, 0x97, 0x31)


def rrect(px, py, cx, cy, hw, hh, r):
    qx, qy = abs(px - cx) - hw + r, abs(py - cy) - hh + r
    return math.hypot(max(qx, 0), max(qy, 0)) + min(max(qx, qy), 0) - r


def capsule(px, py, ax, ay, bx, by, r):
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - ax - t * dx, py - ay - t * dy) - r


def cov(d):
    """Coverage from signed distance (1px anti-aliasing)."""
    return max(0.0, min(1.0, 0.5 - d))


def mix(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def main(out):
    # macOS icon grid: 824px tile centred in 1024 with ~185px corners.
    c, hw, rad = S / 2, 412, 185
    rows = []
    for y in range(S):
        row = bytearray([0])
        py = y + 0.5
        bg = mix(BG_TOP, BG_BOT, y / S)
        for x in range(S):
            px = x + 0.5
            d_tile = rrect(px, py, c, c, hw, hw, rad)
            a = cov(d_tile)
            if a <= 0:
                row += b"\0\0\0\0"
                continue
            col = bg
            # 3px hairline edge
            col = mix(col, EDGE, cov(abs(d_tile + 2) - 1.5))
            # ">" chevron
            d = min(
                capsule(px, py, 300, 360, 470, 512, 34),
                capsule(px, py, 470, 512, 300, 664, 34),
            )
            col = mix(col, ACCENT, cov(d))
            # "_" cursor
            col = mix(col, FG, cov(rrect(px, py, 640, 650, 120, 30, 30)))
            # agent "asking" dot
            col = mix(col, ASK, cov(math.hypot(px - 720, py - 330) - 46))
            row += bytes(int(round(v)) for v in col) + bytes([int(round(a * 255))])
        rows.append(bytes(row))
    raw = b"".join(rows)

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", S, S, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 9))
    png += chunk(b"IEND", b"")
    with open(out, "wb") as f:
        f.write(png)


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "icon.png")
