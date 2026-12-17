#!/usr/bin/env python3
"""Generate the macOS squircle-masked app icon PNG from assets/icon-full.png.

Reads a full-bleed square PNG (default: assets/icon-full.png), scales it to
the standard macOS 824x824 icon grid inside a 1024x1024 canvas, applies an
Apple continuous-curvature squircle mask, a subtle top rim catchlight, and a
soft analytical drop shadow.

No third-party Python dependencies required (uses `sips` on macOS when
available for high-quality CoreGraphics resampling, with a pure-Python
bilinear fallback).

usage: make-icon.py [OUT.png] [--source SRC.png] [--size 1024]
"""
import math
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib


def decode_png(path):
    """Minimal PNG decoder supporting 8-bit RGB (type 2) and RGBA (type 6)."""
    with open(path, "rb") as f:
        data = f.read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"Not a PNG file: {path}")

    pos = 8
    width = height = bit_depth = color_type = 0
    idat = bytearray()
    while pos < len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        tag = data[pos + 4 : pos + 8]
        chunk = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if tag == b"IHDR":
            width, height, bit_depth, color_type, comp, filt, interlace = struct.unpack(">IIBBBBB", chunk)
            if bit_depth != 8 or color_type not in (2, 6) or interlace != 0:
                raise ValueError(f"Unsupported PNG format: depth={bit_depth} type={color_type} interlace={interlace}")
        elif tag == b"IDAT":
            idat += chunk
        elif tag == b"IEND":
            break

    bpp = 4 if color_type == 6 else 3
    stride = width * bpp
    raw = zlib.decompress(bytes(idat))
    out = bytearray(height * stride)

    def paeth(a, b, c):
        p = a + b - c
        pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
        if pa <= pb and pa <= pc:
            return a
        return b if pb <= pc else c

    in_pos = 0
    for y in range(height):
        ftype = raw[in_pos]
        in_pos += 1
        row_start = y * stride
        prev_start = (y - 1) * stride
        for x in range(stride):
            v = raw[in_pos + x]
            a = out[row_start + x - bpp] if x >= bpp else 0
            b = out[prev_start + x] if y > 0 else 0
            c = out[prev_start + x - bpp] if (y > 0 and x >= bpp) else 0
            if ftype == 0:
                val = v
            elif ftype == 1:
                val = (v + a) & 0xFF
            elif ftype == 2:
                val = (v + b) & 0xFF
            elif ftype == 3:
                val = (v + ((a + b) >> 1)) & 0xFF
            elif ftype == 4:
                val = (v + paeth(a, b, c)) & 0xFF
            else:
                raise ValueError(f"Unknown PNG filter {ftype}")
            out[row_start + x] = val
        in_pos += stride
    return width, height, bpp, out


def encode_png(path, width, height, rows):
    raw = b"".join(rows)

    def chunk(tag, payload):
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", zlib.crc32(tag + payload) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 9))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)


def resize_png(src_path, target_size):
    """Resize PNG to target_size x target_size, preferring macOS sips."""
    if shutil.which("sips"):
        with tempfile.TemporaryDirectory() as td:
            tmp = os.path.join(td, "resized.png")
            subprocess.run(
                ["sips", "-s", "format", "png", "-z", str(target_size), str(target_size), src_path, "--out", tmp],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            return decode_png(tmp)

    w, h, bpp, buf = decode_png(src_path)
    out = bytearray(target_size * target_size * bpp)
    for y in range(target_size):
        sy = (y + 0.5) * h / target_size - 0.5
        y0 = max(0, min(h - 1, int(math.floor(sy))))
        y1 = max(0, min(h - 1, y0 + 1))
        fy = sy - y0
        for x in range(target_size):
            sx = (x + 0.5) * w / target_size - 0.5
            x0 = max(0, min(w - 1, int(math.floor(sx))))
            x1 = max(0, min(w - 1, x0 + 1))
            fx = sx - x0
            i00 = (y0 * w + x0) * bpp
            i10 = (y0 * w + x1) * bpp
            i01 = (y1 * w + x0) * bpp
            i11 = (y1 * w + x1) * bpp
            dst = (y * target_size + x) * bpp
            for c in range(bpp):
                top = buf[i00 + c] * (1 - fx) + buf[i10 + c] * fx
                bot = buf[i01 + c] * (1 - fx) + buf[i11 + c] * fx
                out[dst + c] = int(round(top * (1 - fy) + bot * fy))
    return target_size, target_size, bpp, out


def squircle_sdf(px, py, cx, cy, half_size, n=5.0):
    """Approximate Euclidean signed distance to an Apple-style superellipse squircle."""
    nx = abs(px - cx) / half_size
    ny = abs(py - cy) / half_size
    if nx == 0.0 and ny == 0.0:
        return -half_size
    xn = nx**n
    yn = ny**n
    f = (xn + yn) ** (1.0 / n) - 1.0
    # Gradient magnitude of (|x|^n + |y|^n)^(1/n)
    denom = (xn + yn) ** (1.0 - 1.0 / n)
    gx = (nx ** (n - 1.0)) / denom if nx > 0 else 0.0
    gy = (ny ** (n - 1.0)) / denom if ny > 0 else 0.0
    g = math.hypot(gx, gy)
    return (f / g) * half_size if g > 1e-9 else f * half_size


def main(out_path, src_path, canvas_size=1024):
    # macOS icon grid: 824px tile centered in 1024px canvas (~80.47%).
    tile = int(round(canvas_size * (824.0 / 1024.0)))
    if tile % 2 != canvas_size % 2:
        tile += 1
    pad = (canvas_size - tile) // 2
    half = tile / 2.0
    cx = cy = canvas_size / 2.0
    scale = canvas_size / 1024.0

    sw, sh, bpp, src = resize_png(src_path, tile)
    assert sw == tile and sh == tile

    shadow_dy = 14.0 * scale
    shadow_sigma = 18.0 * scale
    shadow_max_a = 0.38

    rows = []
    for y in range(canvas_size):
        row = bytearray([0])
        py = y + 0.5
        sy = y - pad
        in_y = 0 <= sy < tile
        # Subtle top-to-bottom rim light factor
        rim_strength = 0.16 * max(0.0, 1.0 - (py - pad) / tile) + 0.04
        for x in range(canvas_size):
            px = x + 0.5
            d = squircle_sdf(px, py, cx, cy, half)
            cov = max(0.0, min(1.0, 0.5 - d))

            # Analytical soft drop shadow outside/under the squircle
            ds = squircle_sdf(px, py - shadow_dy, cx, cy, half - 2.0 * scale)
            if ds <= 0.0:
                sh_a = shadow_max_a
            elif ds < shadow_sigma * 3.2:
                t = ds / shadow_sigma
                sh_a = shadow_max_a * math.exp(-0.5 * t * t)
            else:
                sh_a = 0.0

            if cov <= 0.0:
                if sh_a <= 0.002:
                    row += b"\0\0\0\0"
                else:
                    row += bytes((0, 0, 0, int(round(sh_a * 255))))
                continue

            sx = x - pad
            cx_i = min(tile - 1, max(0, sx))
            cy_i = min(tile - 1, max(0, sy)) if in_y else (0 if sy < 0 else tile - 1)
            off = (cy_i * tile + cx_i) * bpp
            r, g, b = float(src[off]), float(src[off + 1]), float(src[off + 2])

            # Hairline inner rim catchlight along the squircle edge
            rim_d = abs(d + 1.2 * scale) - 0.9 * scale
            rim_cov = max(0.0, min(1.0, 0.5 - rim_d))
            if rim_cov > 0.0:
                k = rim_cov * rim_strength
                r = r + (255.0 - r) * k
                g = g + (255.0 - g) * k
                b = b + (255.0 - b) * k

            # Composite foreground over drop shadow
            out_a = cov + sh_a * (1.0 - cov)
            if out_a > 0.0:
                inv = cov / out_a
                rr = int(round(r * inv))
                gg = int(round(g * inv))
                bb = int(round(b * inv))
                aa = int(round(out_a * 255.0))
                row += bytes((min(255, rr), min(255, gg), min(255, bb), min(255, aa)))
            else:
                row += b"\0\0\0\0"
        rows.append(bytes(row))

    encode_png(out_path, canvas_size, canvas_size, rows)


if __name__ == "__main__":
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    src_path = os.path.join(root, "assets", "icon-full.png")
    out_path = os.path.join(root, "assets", "icon.png")
    size = 1024

    args = sys.argv[1:]
    i = 0
    positional = []
    while i < len(args):
        if args[i] == "--source" and i + 1 < len(args):
            src_path = args[i + 1]
            i += 2
        elif args[i] == "--size" and i + 1 < len(args):
            size = int(args[i + 1])
            i += 2
        else:
            positional.append(args[i])
            i += 1
    if positional:
        out_path = positional[0]

    main(out_path, src_path, canvas_size=size)
