"""Builds crates/exact-wsi/tests/data/tiny.ndpi and tiny_z.ndpi (the same with three focal planes, tag 65424 in nanometres): a miniature NDPI (levels as single JPEG strips with restart intervals and the
table of their positions in tag 65426, SOF size 0 as the scanners write it, a macro picture). Run: python3 make_ndpi_fixture.py"""
import io, os, struct
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))

def picture(w, h, shift=0):
    im = Image.new("RGB", (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            px[x, y] = (((x * 255) // w + shift) % 256, (y * 255) // h, ((x // 16 + y // 16) % 2) * 200 + 20)
    return im

def jpeg(im, restart_blocks=0):
    b = io.BytesIO()
    kw = dict(quality=92, subsampling=0)
    if restart_blocks:
        kw["restart_marker_blocks"] = restart_blocks
    im.save(b, "JPEG", **kw)
    return b.getvalue()

def zero_sof(data):
    i = data.index(b"\xff\xc0")
    return data[: i + 5] + b"\0\0\0\0" + data[i + 9 :]

def restart_starts(data):
    """Positions (relative to the strip) of the first byte after the SOS header and after every restart marker."""
    i = 2
    while True:
        m, l = data[i + 1], struct.unpack(">H", data[i + 2 : i + 4])[0]
        i += 2 + l
        if m == 0xDA:
            break
    starts = [i]
    while i < len(data) - 2:
        if data[i] == 0xFF and 0xD0 <= data[i + 1] <= 0xD7:
            starts.append(i + 2)
            i += 2
        else:
            i += 1
    return starts

W0, H0, N = 512, 256, 16          # level 0: 64 MCUs a row, 16 MCUs an interval -> 4 intervals a row

def build(zs):
    """zs: None for a single plane without the focal tag, else the focal positions (nm); planes follow each other like a scanner writes them."""
    out = bytearray(b"II*\0\0\0\0\0")
    def add(b):
        off = len(out); out.extend(b)
        if len(out) % 2: out.append(0)
        return off
    props = b"Objective.Lens.Magnificant=20\r\nProduct=TINY\r\n\0"
    entries_of = []
    for zi, z in enumerate(zs or [None]):
        shift = 40 * zi
        levels = [(W0, H0, jpeg(picture(W0, H0, shift), N), 20.0), (W0 // 2, H0 // 2, jpeg(picture(W0 // 2, H0 // 2, shift)), 20.0)]
        for li, (w, h, data, lens) in enumerate(levels):
            data = zero_sof(data)
            off = add(data)
            e = {256: (3, 1, w), 257: (3, 1, h), 259: (3, 1, 7), 273: (4, 1, off), 279: (4, 1, len(data)),
                 65421: (11, 1, struct.unpack("<I", struct.pack("<f", lens))[0])}
            if z is not None:
                e[65424] = (9, 1, z & 0xFFFFFFFF)
            e[282] = (5, 1, add(struct.pack("<II", 43480, 10))); e[283] = (5, 1, add(struct.pack("<II", 43480, 10))); e[296] = (3, 1, 3)
            if li == 0:
                st = restart_starts(data)
                assert len(st) == (W0 // 8 // N) * (H0 // 8), (len(st))
                e[65426] = (4, len(st), add(struct.pack("<%dI" % len(st), *st)))
                e[65449] = (2, len(props), add(props))
            entries_of.append(e)
    m = (96, 32, jpeg(picture(96, 32)), -1.0)
    data = zero_sof(m[2]); off = add(data)
    entries_of.append({256: (3, 1, m[0]), 257: (3, 1, m[1]), 259: (3, 1, 7), 273: (4, 1, off), 279: (4, 1, len(data)),
                       65421: (11, 1, struct.unpack("<I", struct.pack("<f", m[3]))[0])})
    offs = []
    for e in entries_of:
        offs.append(len(out)); out.extend(b"\0" * (2 + 12 * len(e) + 4))
    for k, e in enumerate(entries_of):
        body = struct.pack("<H", len(e))
        for tag in sorted(e):
            typ, cnt, val = e[tag]
            vb = struct.pack("<H", val) + b"\0\0" if typ == 3 and cnt == 1 else struct.pack("<I", val)
            body += struct.pack("<HHI", tag, typ, cnt) + vb
        body += struct.pack("<I", offs[k + 1] if k + 1 < len(offs) else 0)
        out[offs[k] : offs[k] + len(body)] = body
    out[4:8] = struct.pack("<I", offs[0])
    return bytes(out)

os.makedirs(os.path.join(HERE, "data"), exist_ok=True)
for name, zs in (("tiny.ndpi", None), ("tiny_z.ndpi", [-500, 0, 500])):
    data = build(zs)
    open(os.path.join(HERE, "data", name), "wb").write(data)
    print(name, len(data), "bytes")
