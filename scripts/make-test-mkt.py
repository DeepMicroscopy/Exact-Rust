#!/usr/bin/env python3
"""Writes a small Cellvizio-like MKT file for tests: python3 scripts/make-test-mkt.py out.mkt [frames=600] [size=570] [fps=12].
Every frame is int16 (a gradient, a bright disc that travels from left to right, and the frame number as a bar (rows 40-51)), so that
a viewer test can tell the frames apart."""
import struct, sys

out = sys.argv[1]
n = int(sys.argv[2]) if len(sys.argv) > 2 else 600
w = h = int(sys.argv[3]) if len(sys.argv) > 3 else 570
fps = float(sys.argv[4]) if len(sys.argv) > 4 else 12.0


def chunk(ctype, size):
    return b"\n<CSTA" + b"\0\0" + struct.pack(">H", ctype) + struct.pack(">I", size) + b"\0\0"


buf = bytearray()
entries = []
r2 = (h / 6) ** 2
for f in range(n):
    entries.append((2, len(buf)))
    buf += chunk(2, w * h * 2)
    cx, cy = int(w * (0.2 + 0.6 * f / n)), h // 2
    bar = int(w * (f + 1) / n)  # the bar: its length tells the frame
    rows = bytearray()
    for y in range(h):
        for x in range(w):
            v = 200 + x * 2
            if (x - cx) ** 2 + (y - cy) ** 2 < r2:
                v += 2500
            if 40 <= y < 52:
                v = 4000 if x < bar else 0  # white on black: its length is the frame
            rows += struct.pack("<h", v)
    buf += rows
body = struct.pack("<I", len(entries)) + b"".join(struct.pack("<III", t, o, 0) for t, o in entries)
body += f"width={w}\nheight={h}\nframerate={fps}\nfovx=240\nfovy=240\n".encode()
buf += chunk(5, len(body)) + body
open(out, "wb").write(buf)
print(f"{out}: {n} frames of {w}x{h} at {fps} fps")
