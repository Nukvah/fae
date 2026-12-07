"""B4: the encoders in the Rust back end against the Python ones they replace (docs/rust-backend-plan.md).

    python tests/backend/encoders_check.py          # synthetic images + the stage test inputs
    python tests/backend/encoders_check.py --own    # also own photos in tests/parity/images/ (slower)

The reference is fastedit/output.py, jpeg.py and avif.py (encode_lossy_py, save_image_py, ...), kept until
the owner's check on Windows. What has to match:
- WebP lossless / lossy (libwebp, the same version as Pillow's): the same bytes;
- JPEG through cjpegli (when encoders/cjpegli.exe is there) and the Pillow fallback (libjpeg-turbo): the
  same bytes;
- AVIF: the 10-bit YUV conversion and the muxer byte for byte (the muxer on AV1 streams taken from
  Pillow's AVIF files);
- PNG: the same pixels and ICC profile (Pillow's filters are ported exactly; zlib is zlib-rs instead of
  Pillow's zlib-ng, so the bytes and size differ a little: the sizes are printed);
- the options as the UI sends them (odd values too) give the same settings used, or both fail;
- output names (_<w>x<h>, _1, _2 ... when taken), save_image's files;
- the encoded compare's cancellation: a newer request kills a running cjpegli (a stand-in, Unix) and
  discards a running AVIF encode;
- libaom (built in): not Pillow's libavif / aom build or settings, so no byte check: Pillow opens its files
  (alpha and ICC kept) at every setting the UI offers, and the quality is close to Pillow's aom at the same
  quality / speed / chroma (sizes and mean errors printed);
- opening AVIF with rav1d + libyuv's conversion ported: the same pixels and ICC as Pillow, and the same
  file-list thumbnails, for AVIFs from Pillow / aom (4:2:0, 4:2:2, 4:4:4, alpha, limited range, grey),
  the back end's libaom and your own (--own).
"""
from __future__ import annotations

import argparse
import io
import json
import os
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, ROOT)
sys.path.insert(0, os.path.join(ROOT, "tests"))           # fastedit (the back end from Python), pyref (the Python versions it replaced)

import numpy as np  # noqa: E402
from PIL import Image, ImageCms  # noqa: E402

import fae_backend as fb  # noqa: E402
from fastedit import backend  # noqa: E402
from pyref import avif as A, output  # noqa: E402
from fastedit.config import ENCODERS_DIR, IMAGE_EXTS  # noqa: E402
from pyref.jpeg import flatten_rgb, jpeg_opts, jpegli_available  # noqa: E402
from pyref.proc import Cancelled, _TL, preview_begin  # noqa: E402

INPUTS = os.path.join(ROOT, "tests", "stage", "inputs")
OWN = os.path.join(ROOT, "tests", "parity", "images")
FAILS: list[str] = []


def check(label, cond, note=""):
    print(f"  {'ok  ' if cond else 'FAIL'} {label}{('  ' + note) if note else ''}")
    if not cond:
        FAILS.append(label)


def raw(img):
    return img.tobytes(), img.width, img.height, len(img.getbands())


def synthetic():
    rng = np.random.RandomState(7)
    h, w = 181, 263
    y, x = np.mgrid[0:h, 0:w]
    grad = np.stack([x * 255 // (w - 1), y * 255 // (h - 1), (x + y) * 255 // (w + h - 2)], -1).astype(np.uint8)
    noise = rng.randint(0, 256, (h, w, 3), dtype=np.uint8)
    alpha = ((np.hypot(x - w / 2, y - h / 2) < 70) * 255 + (x % 32 < 16) * 60).clip(0, 255).astype(np.uint8)
    out = [
        ("gradient", Image.fromarray(grad, "RGB"), None),
        ("noise", Image.fromarray(noise, "RGB"), None),
        ("gradient+alpha", Image.fromarray(np.dstack([grad, alpha]), "RGBA"), None),
        ("noise+alpha", Image.fromarray(np.dstack([noise, alpha]), "RGBA"), None),
        ("1x1", Image.new("RGB", (1, 1), (12, 200, 99)), None),
        ("wide 3001x2", Image.fromarray(np.resize(noise, (2, 3001, 3)), "RGB"), None),
    ]
    # an ICC profile from a test input (the bytes only have to travel unchanged)
    with Image.open(os.path.join(INPUTS, "icc.png")) as im:
        icc = im.info.get("icc_profile")
    out.append(("gradient+icc", out[0][1], icc))
    out.append(("alpha+big icc", out[2][1], (icc or b"x") * 60))       # > 64 KB: several JPEG APP2 markers
    return out


def inputs(own: bool):
    paths = [os.path.join(INPUTS, n) for n in ("photo.jpg", "icc.png", "rgb.png", "palette_transparent.png", "icc.webp")]
    if own and os.path.isdir(OWN):
        paths += sorted(os.path.join(OWN, n) for n in os.listdir(OWN) if os.path.splitext(n)[1].lower() in IMAGE_EXTS)
    out = []
    for p in paths:
        if not os.path.isfile(p):
            continue
        try:
            with Image.open(p) as im:
                im.load()
                icc = im.info.get("icc_profile")
                img = im.convert("RGBA" if im.has_transparency_data else "RGB")
        except Exception as ex:
            print(f"  skip {os.path.basename(p)}: {ex}")
            continue
        out.append((os.path.basename(p), img, icc))
    return out


def pillow(img, fmt, icc, **kw):
    b = io.BytesIO()
    if icc:
        kw["icc_profile"] = icc
    img.save(b, fmt, **kw)
    return b.getvalue()


def check_image(name, img, icc, b, has_jpegli):
    px, w, h, ch = raw(img)
    # PNG
    want = pillow(img, "PNG", icc, compress_level=9, optimize=True)
    got = fb.encode_png(px, w, h, ch, icc)
    with Image.open(io.BytesIO(got)) as g:
        g.load()
        same_px = g.mode == img.mode and np.array_equal(np.asarray(g), np.asarray(img))
        same_icc = g.info.get("icc_profile") == icc
    check(f"{name}: PNG pixels + ICC", same_px and same_icc,
          f"{'same bytes' if got == want else 'size %d vs Pillow %d (%+.2f %%)' % (len(got), len(want), 100 * (len(got) / len(want) - 1))}")
    # WebP (lossless method 6 takes a minute or more per encode on a big photo)
    if w * h > 4_000_000:
        print(f"  ... {name}: WebP lossless, {w}x{h}, slow (Pillow, then Rust)", flush=True)
    want = pillow(img, "WEBP", icc, lossless=True, quality=100, method=6, exact=True)
    check(f"{name}: WebP lossless bytes", fb.encode_webp(px, w, h, ch, True, 100, 6, True, icc) == want)
    for q in (0, 75, 90):
        r = b.encode(img, "WEBP", {"webp": {"lossless": False, "q": q}}, icc)
        want = output.encode_lossy_py(img, "WEBP", {"webp": {"lossless": False, "q": q}}, icc)
        check(f"{name}: WebP q{q} bytes", r == want)
    # JPEG: Pillow fallback (always), cjpegli (when there)
    for q in (1, 30, 90, 100):
        want = pillow(flatten_rgb(img), "JPEG", icc, quality=q, optimize=True, progressive=True)
        check(f"{name}: JPEG libjpeg-turbo q{q} bytes", fb.encode_jpeg_pillow(px, w, h, ch, q, icc) == want)
    if has_jpegli:
        for o in ({"mode": "q", "q": 85}, {"mode": "d", "d": 1.5}):
            want = output.encode_lossy_py(img, "JPEG", {"jpeg": o}, icc)
            got = b.encode(img, "JPEG", {"jpeg": o}, icc)
            check(f"{name}: JPEG cjpegli {o} bytes", got == want)
    # AVIF: the YUV conversion
    rgb = np.ascontiguousarray(np.asarray(img.convert("RGB")))
    check(f"{name}: AVIF 10-bit YUV", fb.yuv444p10(px, w, h, ch) == A.rgb_to_yuv444p10(rgb))


def check_mux(cases):
    """The muxer on AV1 streams from Pillow's AVIF files (needs Pillow with AVIF)."""
    if not A.avif_available():
        print("  skip muxer: Pillow has no AVIF")
        return
    for name, img, icc in cases:
        if img.mode != "RGB" or img.width * img.height < 64:
            continue
        for kw in ({"quality": 60}, {"quality": 90, "subsampling": "4:4:4"}):
            d = pillow(img, "AVIF", None, **kw)
            stream = d[d.index(b"mdat") + 4:]
            ok = fb.avif_mux(stream, img.width, img.height, icc) == A.mux_avif(stream, img.width, img.height, icc)
            check(f"{name}: AVIF muxer {kw}", ok)


def check_options():
    """The UI's options, odd ones too: the settings used are the same, or both fail."""
    odd = {
        "jpeg": (jpeg_opts, [None, {}, 55, "70", {"q": 33.5}, {"q": 34.5}, {"mode": "D", "d": 0.1875},
                             {"mode": "dist", "d": "2.25"}, {"mode": None, "q": 101, "d": -3}, {"mode": 5, "q": True},
                             {"d": 12.3456}, {"q": "abc"}, {"q": None}, {"d": [1]}]),
        "webp": (output.webp_opts, [None, {}, {"lossless": False, "q": 50.5}, {"lossless": False, "q": "x"},
                                    {"lossless": 0, "q": 300}, {"lossless": None, "q": 2.5}, {"q": -1}, {"q": "nan"}]),
        "avif": (A.avif_opts, [None, {}, {"q": 25.5}, {"q": "33.4", "speed": 9.5, "chroma": "420", "tune": "SSIM"},
                               {"q": None, "speed": None, "chroma": 420, "depth": 8}, {"q": 101, "speed": -2, "depth": "9"},
                               {"chroma": "4:2:0", "tune": "vmaf", "depth": 12, "alpha_q": "auto", "sharpness": None},
                               {"alpha_q": 55.5, "sharpness": "3"}, {"alpha_q": -4, "sharpness": 99}, {"alpha_q": "nan"},
                               {"chroma": True, "tune": 5, "q": [3]}, {"q": "inf"}, {"crf": 25, "aom_q": 70}]),
    }
    for key, (fn, cases) in odd.items():
        fmt = {"jpeg": "JPEG", "webp": "WEBP", "avif": "AVIF"}[key]
        for o in cases:
            try:
                want = ("ok", fn(o))
            except Exception as ex:
                want = ("error", type(ex).__name__)
            try:
                got = ("ok", json.loads(fb.encoder_opts(fmt, json.dumps({key: o}))))
            except Exception as ex:
                got = ("error", type(ex).__name__)
            same = got == want or (want[0] == got[0] == "error")
            check(f"options: {key} {json.dumps(o)}", same, "" if same else f"{got} vs {want}")


_FAKE = {}


def _fake_backend():
    """A back end whose encoders folder has a stand-in cjpegli (Unix only) that waits 5 s, then copies a
    fixed JPEG: the cancellation of a running external encoder, without the real one."""
    if os.name == "nt":
        return None
    if "b" not in _FAKE:
        d = tempfile.mkdtemp(prefix="fae_enc_")
        with open(os.path.join(d, "fixed.jpg"), "wb") as f:
            f.write(pillow(Image.new("RGB", (16, 16), (1, 2, 3)), "JPEG", None, quality=50))
        exe = os.path.join(d, "cjpegli")
        with open(exe, "w") as f:
            f.write(f'#!/bin/sh\nsleep 5\ncp "{d}/fixed.jpg" "$2"\n')
        os.chmod(exe, 0o755)
        _FAKE["b"] = backend.Backend(os.path.join(d, "s.json"), os.path.join(d, "p.json"), d)
    return _FAKE["b"]


def _cancel_run(bb, img, fmt, opts, wait):
    """Starts an encoded-compare encode, makes a newer request after `wait` s: (result, seconds to stop)."""
    res = {}

    def job():
        bb.preview_begin(1000)
        try:
            res["r"] = bb.encode(img, fmt, opts, None, 1000)
        except Cancelled:
            res["r"] = "cancelled"

    t = threading.Thread(target=job)
    t.start()
    time.sleep(wait)
    t0 = time.time()
    bb.preview_begin(1001)
    t.join(120)
    return res.get("r"), time.time() - t0


def check_cancel(b):
    """A newer encoded-compare request kills a running external encoder (the cjpegli stand-in), and the
    result of a running AVIF encode (libaom, in the process) is dropped."""
    fake = _fake_backend()
    if fake is None:
        print("  skip killing an external encoder: the cjpegli stand-in is Unix only")
    else:
        r, dt = _cancel_run(fake, Image.new("RGB", (64, 64), (9, 9, 9)), "JPEG", {"jpeg": {"q": 80}}, 1.0)
        check("cancellation: a newer request kills the running encoder", r == "cancelled" and dt < 3, f"{dt:.2f} s")
    big = Image.fromarray(np.random.RandomState(1).randint(0, 256, (2000, 3000, 3), dtype=np.uint8), "RGB")
    r, dt = _cancel_run(b, big, "AVIF", {"avif": {"q": 80, "speed": 6}}, 0.3)
    check("cancellation: a newer request drops the running AVIF encode", r == "cancelled", f"{dt:.2f} s")
    try:
        b.encode(Image.new("RGB", (8, 8)), "WEBP", {"webp": {"lossless": False}}, None, 999)
        check("cancellation: an old request doesn't start", False)
    except Cancelled:
        check("cancellation: an old request doesn't start", True)


def check_names_and_save(b, has_jpegli):
    d = tempfile.mkdtemp(prefix="fae_out_")
    src = os.path.join(d, "Moonforge.v2.png")
    img = Image.new("RGBA", (40, 30), (10, 20, 30, 128))
    icc = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()  # cjpegli refuses a made-up one
    for fmt, opts in (("PNG", None), ("WEBP", None), ("WEBP", {"webp": {"lossless": False, "q": 70}}),
                      ("JPEG", {"jpeg": {"q": 80}}), ("BMP", None)):
        p_py = output.save_image_py(img, src, fmt, icc, opts)
        p_rs = b.save(img, src, fmt, icc, opts)
        with open(p_py, "rb") as f1, open(p_rs, "rb") as f2:
            a, c = f1.read(), f2.read()
        same = a == c if fmt != "PNG" else np.array_equal(np.asarray(Image.open(io.BytesIO(a))), np.asarray(Image.open(io.BytesIO(c))))
        base = os.path.join(d, "Moonforge.v2_40x30")
        check(f"save {fmt}: names {os.path.basename(p_py)} / {os.path.basename(p_rs)}, same file",
              same and p_rs.startswith(base) and p_py != p_rs)
    check("out_path: next free name", fb.out_path(src, 40, 30, ".png") == os.path.join(d, "Moonforge.v2_40x30_2.png"))
    check("out_path: no extension", fb.out_path(os.path.join(d, ".hidden"), 1, 2, ".webp") == os.path.join(d, ".hidden_1x2.webp"))


AOM_SETTINGS = [{"q": 80, "speed": 6}, {"q": 50, "speed": 8, "chroma": "420"},
                {"q": 90, "speed": 9, "depth": 8, "tune": "ssim", "sharpness": 2, "alpha_q": 100},
                {"q": 70, "speed": 9, "tune": "psnr", "alpha_q": 40}]


def check_aom(cases, b):
    """libaom: Pillow opens the files at the UI's settings, alpha and ICC kept; quality next to Pillow's aom."""
    out = []
    for name, img, icc in cases:
        if img.width * img.height < 64:
            continue
        for o in AOM_SETTINGS:
            o = {"avif": o}
            data, enc, used = b.encode(img, "AVIF", o, icc)
            with Image.open(io.BytesIO(data)) as im:
                im.load()
                back = im.convert(img.mode) if im.mode != img.mode else im.copy()
                ok = im.mode == img.mode and im.info.get("icc_profile") == icc and enc == "aom" and used == A.avif_opts(o["avif"])
            err = np.abs(np.asarray(back).astype(int) - np.asarray(img).astype(int)).mean()
            note = f"{len(data)} bytes, mean error {err:.2f}"
            if A.avif_available():
                ref = output.encode_lossy_py(img, "AVIF", o, icc)[0]
                with Image.open(io.BytesIO(ref)) as r:
                    rerr = np.abs(np.asarray(r.convert(img.mode)).astype(int) - np.asarray(img).astype(int)).mean()
                note += f" (Pillow's aom: {len(ref)} bytes, {rerr:.2f})"
                ok = ok and err < rerr * 2 + 1
            tag = " ".join(f"{k}{v}" for k, v in o["avif"].items())
            check(f"{name}: AVIF aom {tag}", ok, note)
            out.append((f"{name} aom {tag}", data))
    return out


def check_avif_decode(b, encoded, own: bool):
    """Opening AVIF in Rust (rav1d) against Pillow: pixels, ICC, thumbnails."""
    from fastedit.engine import decode_pillow
    from pyref.app import make_thumb_pillow
    d = tempfile.mkdtemp(prefix="fae_avif_")
    files = []
    for n, data in encoded:
        files.append((n, os.path.join(d, f"{len(files)}.avif")))
        with open(files[-1][1], "wb") as f:
            f.write(data)
    if A.avif_available():
        with Image.open(os.path.join(INPUTS, "photo.jpg")) as im:
            rgb = im.convert("RGB")
        a = np.asarray(rgb)
        alpha = (np.arange(a.shape[1])[None, :] * 255 // a.shape[1]).repeat(a.shape[0], 0).astype(np.uint8)
        variants = [("4:2:0", rgb, {"quality": 70}), ("4:4:4", rgb, {"quality": 90, "subsampling": "4:4:4"}),
                    ("4:2:2", rgb, {"quality": 80, "subsampling": "4:2:2"}),
                    ("alpha", Image.fromarray(np.dstack([a, alpha])), {"quality": 75}),
                    ("grey", rgb.convert("L"), {"quality": 80}), ("limited range", rgb, {"quality": 80, "range": "limited"}),
                    ("odd size", rgb.crop((0, 0, 399, 265)), {"quality": 60}),
                    ("rotated", rgb, {"quality": 60, "exif": _exif_orientation(6)})]
        for n, img, kw in variants:
            files.append((f"Pillow {n}", os.path.join(d, f"{len(files)}.avif")))
            img.save(files[-1][1], "AVIF", **kw)
    files.append(("rgb.avif", os.path.join(INPUTS, "rgb.avif")))
    if own and os.path.isdir(OWN):
        files += [(n, os.path.join(OWN, n)) for n in sorted(os.listdir(OWN)) if n.lower().endswith(".avif")]
    for n, p in files:
        r = b.decode(p)
        if r is None:
            print(f"  skip {n}: not opened in Rust (a grid or sequence: Pillow opens it)")
            continue
        try:
            (px, w, h, ch), icc = decode_pillow(p)
        except Exception as ex:
            print(f"  skip {n}: Pillow can't open it ({ex})")
            continue
        same = (r[1], r[2], r[3]) == (w, h, ch) and r[0] == px and r[4] == icc
        note = ""
        if not same and (r[1], r[2], r[3]) == (w, h, ch):
            diff = np.abs(np.frombuffer(r[0], np.uint8).astype(int) - np.frombuffer(px, np.uint8).astype(int))
            note = f"max {diff.max()}, mean {diff.mean():.4f}, icc {'same' if r[4] == icc else 'differs'}"
        check(f"AVIF open {n} ({w} x {h} x {ch}): same pixels + ICC as Pillow", same, note)
        check(f"AVIF thumbnail {n}: same bytes", b.thumb(p, 224) == make_thumb_pillow(p))


def _exif_orientation(o):
    e = Image.Exif()
    e[0x0112] = o
    return e.tobytes()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--own", action="store_true", help="also own photos in tests/parity/images/")
    a = ap.parse_args()
    print(f"fae_backend {fb.version()}; encoders: {ENCODERS_DIR}")
    b = backend.shared()
    has_jpegli = jpegli_available()
    print(f"cjpegli: {'yes' if has_jpegli else 'no (JPEG checks: the Pillow fallback only)'}; libaom {fb.aom_version()}")
    nojpegli = backend.Backend(*(os.path.join(tempfile.mkdtemp(), n) for n in ("s.json", "p.json")), None)
    r = nojpegli.encode(Image.new("RGB", (8, 8)), "JPEG", {"jpeg": {"mode": "d", "q": 70}})
    check("no cjpegli: the libjpeg-turbo fallback", r[1] == "pillow" and r[0] == pillow(Image.new("RGB", (8, 8)), "JPEG", None, quality=70, optimize=True, progressive=True))
    cases = synthetic() + inputs(a.own)
    for name, img, icc in cases:
        print(f"{name} ({img.width} x {img.height} {img.mode}{', ICC' if icc else ''})")
        check_image(name, img, icc, b, has_jpegli)
    print("muxer")
    check_mux(cases)
    print("options")
    check_options()
    print("save / names")
    check_names_and_save(b, has_jpegli)
    print("libaom")
    encoded = check_aom(cases, b)
    print("opening AVIF")
    check_avif_decode(b, encoded, a.own)
    print("stand-in encoders / cancellation")
    check_cancel(b)
    print("ALL OK" if not FAILS else f"{len(FAILS)} FAILED")
    return 1 if FAILS else 0


if __name__ == "__main__":
    sys.exit(main())
