"""AVIF output: the container muxer and YUV conversion (the Rust back end's reference), the options as the UI
sends them, and Pillow's libavif/aom at the same settings (a quality reference for the back end's libaom)."""
from __future__ import annotations

import io
import struct
import numpy as np
from PIL import Image, features
from fastedit.config import AVIF_Q_DEFAULT, AVIF_SPEED_DEFAULT


# ---------------------------------------------------------------------------
# RGB -> 10-bit full-range BT.709 YUV 4:4:4; an AV1 OBU stream -> AVIF container
# ---------------------------------------------------------------------------


class _Bits:
    def __init__(self, data: bytes):
        self.d, self.p = data, 0

    def f(self, n: int) -> int:
        v = 0
        for _ in range(n):
            byte = self.d[self.p >> 3]
            v = (v << 1) | ((byte >> (7 - (self.p & 7))) & 1)
            self.p += 1
        return v

    def uvlc(self) -> int:
        lz = 0
        while not self.f(1):
            lz += 1
            if lz >= 32:
                return (1 << 32) - 1
        return (1 << lz) - 1 + self.f(lz)


def _leb128(d: bytes, p: int) -> tuple[int, int]:
    v = 0
    for i in range(8):
        b = d[p + i]
        v |= (b & 0x7F) << (7 * i)
        if not b & 0x80:
            return v, p + i + 1
    raise ValueError("bad leb128")


def split_obus(data: bytes) -> list[tuple[int, bytes]]:
    """[(obu_type, full obu bytes incl. header)], requires obu_has_size_field."""
    out, p = [], 0
    while p < len(data):
        start = p
        h = data[p]
        typ, ext, has_size = (h >> 3) & 0xF, (h >> 2) & 1, (h >> 1) & 1
        p += 1 + ext
        if not has_size:
            raise ValueError("OBU without size field")
        size, p = _leb128(data, p)
        p += size
        out.append((typ, data[start:p]))
    return out


def parse_seq_header(obu: bytes) -> dict:
    h = obu[0]
    p = 1 + ((h >> 2) & 1)
    _, p = _leb128(obu, p)
    b = _Bits(obu[p:])
    prof = b.f(3)
    b.f(1)  # still_picture
    reduced = b.f(1)
    tier = 0
    if reduced:
        level = b.f(5)
    else:
        timing = b.f(1)
        dmi = 0
        bdl = 0
        if timing:
            b.f(32); b.f(32)
            if b.f(1):
                b.uvlc()
            dmi = b.f(1)
            if dmi:
                bdl = b.f(5) + 1
                b.f(32); b.f(5); b.f(5)
        idd = b.f(1)
        cnt = b.f(5) + 1
        level = None
        for i in range(cnt):
            b.f(12)
            lv = b.f(5)
            t = b.f(1) if lv > 7 else 0
            if i == 0:
                level, tier = lv, t
            if dmi and b.f(1):
                b.f(bdl); b.f(bdl); b.f(1)
            if idd and b.f(1):
                b.f(4)
    wb, hb = b.f(4) + 1, b.f(4) + 1
    b.f(wb); b.f(hb)
    if not reduced and b.f(1):
        b.f(4); b.f(3)
    b.f(1); b.f(1); b.f(1)
    if not reduced:
        b.f(1); b.f(1); b.f(1); b.f(1)
        order_hint = b.f(1)
        if order_hint:
            b.f(1); b.f(1)
        force_sct = 2 if b.f(1) else b.f(1)
        if force_sct > 0:
            if not b.f(1):
                b.f(1)
        if order_hint:
            b.f(3)
    b.f(1); b.f(1); b.f(1)
    # color_config
    hbd = b.f(1)
    twelve = b.f(1) if (prof == 2 and hbd) else 0
    mono = 0 if prof == 1 else b.f(1)
    cp = tc = mc = 2
    if b.f(1):
        cp, tc, mc = b.f(8), b.f(8), b.f(8)
    csp = 0
    if mono:
        sx = sy = 1
    elif cp == 1 and tc == 13 and mc == 0:
        sx = sy = 0
    else:
        b.f(1)
        if prof == 0:
            sx = sy = 1
        elif prof == 1:
            sx = sy = 0
        elif twelve:
            sx = b.f(1)
            sy = b.f(1) if sx else 0
        else:
            sx, sy = 1, 0
        if sx and sy:
            csp = b.f(2)
    return {"profile": prof, "level": level, "tier": tier, "high_bitdepth": hbd, "twelve_bit": twelve,
            "mono": mono, "sx": sx, "sy": sy, "csp": csp,
            "depth": 12 if twelve else (10 if hbd else 8)}


def _box(typ: bytes, payload: bytes) -> bytes:
    return struct.pack(">I", 8 + len(payload)) + typ + payload


def _fbox(typ: bytes, ver: int, flags: int, payload: bytes) -> bytes:
    return _box(typ, struct.pack(">I", (ver << 24) | flags) + payload)


def mux_avif(obu_stream: bytes, width: int, height: int, icc: bytes | None = None,
             nclx=(1, 13, 1, 1)) -> bytes:
    """Wrap a single-frame AV1 OBU stream into a still-image AVIF file."""
    obus = split_obus(obu_stream)
    seq = next((o for t, o in obus if t == 1), None)
    if seq is None:
        raise ValueError("no sequence header in AV1 stream")
    item = b"".join(o for t, o in obus if t not in (2, 15))   # drop temporal delimiters / padding
    s = parse_seq_header(seq)
    av1c = bytes([
        0x81,
        (s["profile"] << 5) | (s["level"] & 0x1F),
        (s["tier"] << 7) | (s["high_bitdepth"] << 6) | (s["twelve_bit"] << 5) | (s["mono"] << 4)
        | (s["sx"] << 3) | (s["sy"] << 2) | (s["csp"] & 3),
        0,
    ]) + seq
    ch = 1 if s["mono"] else 3
    props = [
        _fbox(b"ispe", 0, 0, struct.pack(">II", width, height)),
        _fbox(b"pixi", 0, 0, bytes([ch] + [s["depth"]] * ch)),
        _box(b"av1C", av1c),
        _box(b"colr", b"nclx" + struct.pack(">HHHB", nclx[0], nclx[1], nclx[2], (nclx[3] & 1) << 7)),
    ]
    if icc:
        props.append(_box(b"colr", b"prof" + icc))
    assoc = [(1, False), (2, False), (3, True), (4, False)] + ([(5, False)] if icc else [])
    ipma = _fbox(b"ipma", 0, 0, struct.pack(">IHB", 1, 1, len(assoc))
                 + bytes(((0x80 if ess else 0) | idx) for idx, ess in assoc))
    iprp = _box(b"iprp", _box(b"ipco", b"".join(props)) + ipma)
    ftyp = _box(b"ftyp", b"avif" + struct.pack(">I", 0) + b"avifmif1miaf")
    hdlr = _fbox(b"hdlr", 0, 0, struct.pack(">I", 0) + b"pict" + bytes(12) + b"\0")
    pitm = _fbox(b"pitm", 0, 0, struct.pack(">H", 1))
    iinf = _fbox(b"iinf", 0, 0, struct.pack(">H", 1)
                 + _fbox(b"infe", 2, 0, struct.pack(">HH", 1, 0) + b"av01" + b"\0"))

    def build(offset: int) -> bytes:
        iloc = _fbox(b"iloc", 0, 0, bytes([0x44, 0x00]) + struct.pack(">HHHHII", 1, 1, 0, 1, offset, len(item)))
        return _fbox(b"meta", 0, 0, hdlr + pitm + iloc + iinf + iprp)

    meta = build(0)
    offset = len(ftyp) + len(meta) + 8      # data starts right after the mdat header
    meta = build(offset)
    return ftyp + meta + _box(b"mdat", item)


def rgb_to_yuv444p10(rgb) -> bytes:
    """uint8 HxWx3 sRGB -> planar 10-bit little-endian Y, Cb, Cr (full range, BT.709 matrix)."""
    f = rgb.astype(np.float32) * (1.0 / 255.0)
    r, g, b_ = f[..., 0], f[..., 1], f[..., 2]
    y = 0.2126 * r + 0.7152 * g + 0.0722 * b_
    cb = (b_ - y) / 1.8556
    cr = (r - y) / 1.5748
    planes = [y * 1023.0, cb * 1023.0 + 512.0, cr * 1023.0 + 512.0]
    return b"".join(np.clip(np.rint(pl), 0, 1023).astype("<u2").tobytes() for pl in planes)


def ivf_payload(data: bytes) -> bytes:
    """IVF container -> concatenated OBUs of the first frame (raw OBU input passes through)."""
    if data[:4] != b"DKIF":
        return data
    hdr = struct.unpack("<H", data[6:8])[0]
    size = struct.unpack("<I", data[hdr:hdr + 4])[0]
    return data[hdr + 12:hdr + 12 + size]


# ---------------------------------------------------------------------------
# AVIF encoding: SVT-AV1 (preferred) or Pillow's libavif/aom (fallback, also used for alpha)
# ---------------------------------------------------------------------------
def avif_available() -> bool:
    """Pillow AVIF support: the quality reference and the files the decoder checks open."""
    try:
        return bool(features.check("avif"))
    except Exception:
        return False


def _clampi(v, lo, hi, default):
    try:
        return int(min(hi, max(lo, round(float(v)))))
    except (TypeError, ValueError):
        return default


def _auto(v, lo, hi):
    """An option that may be "auto" (or missing / not a number): "auto"; else clamped to lo..hi."""
    try:
        f = float(v)
    except (TypeError, ValueError):
        return "auto"
    return "auto" if f != f else int(min(hi, max(lo, round(f))))


def avif_opts(o) -> dict:
    o = o if isinstance(o, dict) else {}
    s = lambda k: o[k].lower() if isinstance(o.get(k), str) else None
    return {"q": _clampi(o.get("q"), 0, 100, AVIF_Q_DEFAULT),
            "speed": _clampi(o.get("speed"), 0, 9, AVIF_SPEED_DEFAULT),
            "chroma": "420" if (o.get("chroma") == "420" or (isinstance(o.get("chroma"), (int, float))
                                and not isinstance(o.get("chroma"), bool) and o.get("chroma") == 420)) else "444",
            "tune": s("tune") if s("tune") in ("ssim", "psnr") else "iq",
            "depth": 8 if _clampi(o.get("depth"), 8, 10, 10) < 9 else 10,
            "alpha_q": _auto(o.get("alpha_q"), 0, 100),
            "sharpness": _auto(o.get("sharpness"), 0, 7)}


def encode_avif(img: Image.Image, opts=None, icc: bytes | None = None) -> tuple[bytes, str]:
    """Pillow's libavif / aom at the same quality, speed, chroma and depth (not the same bytes: the tune,
    threads and libaom version differ)."""
    o = avif_opts(opts)
    if img.mode not in ("RGB", "RGBA"):
        img = img.convert("RGB")
    if not avif_available():
        raise RuntimeError("Pillow has no AVIF (pip install -U pillow, 11.2 or newer)")
    kw = dict(quality=o["q"], speed=o["speed"], subsampling="4:2:0" if o["chroma"] == "420" else "4:4:4", range="full")
    if icc:
        kw["icc_profile"] = icc
    buf = io.BytesIO()
    try:
        img.save(buf, "AVIF", codec="aom", **kw)
        enc = "aom"
    except Exception:
        buf = io.BytesIO()
        img.save(buf, "AVIF", **kw)
        enc = "avif"
    return buf.getvalue(), enc
