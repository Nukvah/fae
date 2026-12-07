//! AVIF output (B4; avif.py): RGB → full-range BT.709 YUV, encoded by libaom (crate fae-aom), the AV1 OBU
//! stream → a still-image AVIF file (own muxer, byte-exact against avif.py's), with an alpha item for RGBA.

use crate::{Error, ErrorKind};

fn bad(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Failed, msg)
}

/// MSB-first bit reader over a byte slice (avif.py `_Bits`).
struct Bits<'a> {
    d: &'a [u8],
    p: usize,
}

impl Bits<'_> {
    fn f(&mut self, n: u32) -> Result<u64, Error> {
        let mut v = 0u64;
        for _ in 0..n {
            let byte = *self.d.get(self.p >> 3).ok_or_else(|| bad("AV1 sequence header: truncated"))?;
            v = (v << 1) | ((byte >> (7 - (self.p & 7))) & 1) as u64;
            self.p += 1;
        }
        Ok(v)
    }

    fn uvlc(&mut self) -> Result<u64, Error> {
        let mut lz = 0;
        while self.f(1)? == 0 {
            lz += 1;
            if lz >= 32 {
                return Ok((1 << 32) - 1);
            }
        }
        Ok((1u64 << lz) - 1 + self.f(lz)?)
    }
}

fn leb128(d: &[u8], p: usize) -> Result<(usize, usize), Error> {
    let mut v = 0usize;
    for i in 0..8 {
        let b = *d.get(p + i).ok_or_else(|| bad("bad leb128"))?;
        v |= ((b & 0x7F) as usize) << (7 * i);
        if b & 0x80 == 0 {
            return Ok((v, p + i + 1));
        }
    }
    Err(bad("bad leb128"))
}

/// [(obu_type, the whole OBU incl. header)]; every OBU must have its size field.
pub fn split_obus(data: &[u8]) -> Result<Vec<(u8, &[u8])>, Error> {
    let (mut out, mut p) = (vec![], 0);
    while p < data.len() {
        let start = p;
        let h = data[p];
        let (typ, ext, has_size) = ((h >> 3) & 0xF, (h >> 2) & 1, (h >> 1) & 1);
        p += 1 + ext as usize;
        if has_size == 0 {
            return Err(bad("OBU without size field"));
        }
        let (size, q) = leb128(data, p)?;
        p = q + size;
        if p > data.len() {
            return Err(bad("OBU past the end of the stream"));
        }
        out.push((typ, &data[start..p]));
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeqHeader {
    pub profile: u8,
    pub level: u8,
    pub tier: u8,
    pub high_bitdepth: u8,
    pub twelve_bit: u8,
    pub mono: u8,
    pub sx: u8,
    pub sy: u8,
    pub csp: u8,
    pub depth: u8,
}

/// The fields of a sequence header OBU that av1C and pixi need (avif.py `parse_seq_header`).
pub fn parse_seq_header(obu: &[u8]) -> Result<SeqHeader, Error> {
    let h = *obu.first().ok_or_else(|| bad("empty OBU"))?;
    let p = 1 + ((h >> 2) & 1) as usize;
    let (_, p) = leb128(obu, p)?;
    let mut b = Bits { d: &obu[p..], p: 0 };
    let prof = b.f(3)? as u8;
    b.f(1)?; // still_picture
    let reduced = b.f(1)?;
    let mut tier = 0u8;
    let level: u8;
    if reduced != 0 {
        level = b.f(5)? as u8;
    } else {
        let timing = b.f(1)?;
        let (mut dmi, mut bdl) = (0, 0);
        if timing != 0 {
            b.f(32)?;
            b.f(32)?;
            if b.f(1)? != 0 {
                b.uvlc()?;
            }
            dmi = b.f(1)?;
            if dmi != 0 {
                bdl = b.f(5)? as u32 + 1;
                b.f(32)?;
                b.f(5)?;
                b.f(5)?;
            }
        }
        let idd = b.f(1)?;
        let cnt = b.f(5)? + 1;
        let mut lvl = None;
        for i in 0..cnt {
            b.f(12)?;
            let lv = b.f(5)? as u8;
            let t = if lv > 7 { b.f(1)? as u8 } else { 0 };
            if i == 0 {
                lvl = Some(lv);
                tier = t;
            }
            if dmi != 0 && b.f(1)? != 0 {
                b.f(bdl)?;
                b.f(bdl)?;
                b.f(1)?;
            }
            if idd != 0 && b.f(1)? != 0 {
                b.f(4)?;
            }
        }
        level = lvl.unwrap_or(0);
    }
    let (wb, hb) = (b.f(4)? as u32 + 1, b.f(4)? as u32 + 1);
    b.f(wb)?;
    b.f(hb)?;
    if reduced == 0 && b.f(1)? != 0 {
        b.f(4)?;
        b.f(3)?;
    }
    b.f(1)?;
    b.f(1)?;
    b.f(1)?;
    if reduced == 0 {
        b.f(1)?;
        b.f(1)?;
        b.f(1)?;
        b.f(1)?;
        let order_hint = b.f(1)?;
        if order_hint != 0 {
            b.f(1)?;
            b.f(1)?;
        }
        let force_sct = if b.f(1)? != 0 { 2 } else { b.f(1)? };
        if force_sct > 0 && b.f(1)? == 0 {
            b.f(1)?;
        }
        if order_hint != 0 {
            b.f(3)?;
        }
    }
    b.f(1)?;
    b.f(1)?;
    b.f(1)?;
    // color_config
    let hbd = b.f(1)? as u8;
    let twelve = if prof == 2 && hbd != 0 { b.f(1)? as u8 } else { 0 };
    let mono = if prof == 1 { 0 } else { b.f(1)? as u8 };
    let (mut cp, mut tc, mut mc) = (2, 2, 2);
    if b.f(1)? != 0 {
        cp = b.f(8)?;
        tc = b.f(8)?;
        mc = b.f(8)?;
    }
    let mut csp = 0u8;
    let (sx, sy);
    if mono != 0 {
        (sx, sy) = (1, 1);
    } else if cp == 1 && tc == 13 && mc == 0 {
        (sx, sy) = (0, 0);
    } else {
        b.f(1)?;
        if prof == 0 {
            (sx, sy) = (1, 1);
        } else if prof == 1 {
            (sx, sy) = (0, 0);
        } else if twelve != 0 {
            sx = b.f(1)? as u8;
            sy = if sx != 0 { b.f(1)? as u8 } else { 0 };
        } else {
            (sx, sy) = (1, 0);
        }
        if sx != 0 && sy != 0 {
            csp = b.f(2)? as u8;
        }
    }
    let depth = if twelve != 0 { 12 } else if hbd != 0 { 10 } else { 8 };
    Ok(SeqHeader { profile: prof, level, tier, high_bitdepth: hbd, twelve_bit: twelve, mono, sx, sy, csp, depth })
}

fn bx(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + payload.len());
    v.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    v.extend_from_slice(typ);
    v.extend_from_slice(payload);
    v
}

fn fbx(typ: &[u8; 4], ver: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = (((ver as u32) << 24) | flags).to_be_bytes().to_vec();
    p.extend_from_slice(payload);
    bx(typ, &p)
}

/// Wrap a single-frame AV1 OBU stream into a still-image AVIF file (avif.py `mux_avif`, byte for byte).
/// `nclx` = (colour primaries, transfer, matrix, full range).
pub fn mux(obu_stream: &[u8], width: u32, height: u32, icc: Option<&[u8]>, nclx: (u16, u16, u16, u8)) -> Result<Vec<u8>, Error> {
    let obus = split_obus(obu_stream)?;
    let seq = obus.iter().find(|(t, _)| *t == 1).map(|(_, o)| *o).ok_or_else(|| bad("no sequence header in AV1 stream"))?;
    // drop temporal delimiters / padding
    let item: Vec<u8> = obus.iter().filter(|(t, _)| *t != 2 && *t != 15).flat_map(|(_, o)| o.iter().copied()).collect();
    let s = parse_seq_header(seq)?;
    let mut av1c = vec![
        0x81,
        (s.profile << 5) | (s.level & 0x1F),
        (s.tier << 7) | (s.high_bitdepth << 6) | (s.twelve_bit << 5) | (s.mono << 4) | (s.sx << 3) | (s.sy << 2) | (s.csp & 3),
        0,
    ];
    av1c.extend_from_slice(seq);
    let ch: u8 = if s.mono != 0 { 1 } else { 3 };
    let mut pixi = vec![ch];
    pixi.extend(std::iter::repeat_n(s.depth, ch as usize));
    let mut ispe = width.to_be_bytes().to_vec();
    ispe.extend_from_slice(&height.to_be_bytes());
    let mut nclx_p = b"nclx".to_vec();
    nclx_p.extend_from_slice(&nclx.0.to_be_bytes());
    nclx_p.extend_from_slice(&nclx.1.to_be_bytes());
    nclx_p.extend_from_slice(&nclx.2.to_be_bytes());
    nclx_p.push((nclx.3 & 1) << 7);
    let icc = icc.filter(|i| !i.is_empty());
    let mut props = [fbx(b"ispe", 0, 0, &ispe), fbx(b"pixi", 0, 0, &pixi), bx(b"av1C", &av1c), bx(b"colr", &nclx_p)].concat();
    if let Some(icc) = icc {
        let mut p = b"prof".to_vec();
        p.extend_from_slice(icc);
        props.extend(bx(b"colr", &p));
    }
    let mut assoc: Vec<(u8, bool)> = vec![(1, false), (2, false), (3, true), (4, false)];
    if icc.is_some() {
        assoc.push((5, false));
    }
    let mut ipma_p = vec![0, 0, 0, 1, 0, 1, assoc.len() as u8];
    ipma_p.extend(assoc.iter().map(|&(idx, ess)| if ess { 0x80 } else { 0 } | idx));
    let ipma = fbx(b"ipma", 0, 0, &ipma_p);
    let iprp = bx(b"iprp", &[bx(b"ipco", &props), ipma].concat());
    let ftyp = bx(b"ftyp", b"avif\0\0\0\0avifmif1miaf");
    let mut hdlr_p = vec![0u8; 4];
    hdlr_p.extend_from_slice(b"pict");
    hdlr_p.extend_from_slice(&[0u8; 13]);
    let hdlr = fbx(b"hdlr", 0, 0, &hdlr_p);
    let pitm = fbx(b"pitm", 0, 0, &[0, 1]);
    let mut infe_p = vec![0, 1, 0, 0];
    infe_p.extend_from_slice(b"av01\0");
    let mut iinf_p = vec![0, 1];
    iinf_p.extend(fbx(b"infe", 2, 0, &infe_p));
    let iinf = fbx(b"iinf", 0, 0, &iinf_p);
    let build = |offset: u32| {
        let mut p = vec![0x44, 0x00, 0, 1, 0, 1, 0, 0, 0, 1];
        p.extend_from_slice(&offset.to_be_bytes());
        p.extend_from_slice(&(item.len() as u32).to_be_bytes());
        let iloc = fbx(b"iloc", 0, 0, &p);
        fbx(b"meta", 0, 0, &[&hdlr[..], &pitm, &iloc, &iinf, &iprp].concat())
    };
    let meta = build(0);
    let offset = (ftyp.len() + meta.len() + 8) as u32; // data starts right after the mdat header
    let meta = build(offset);
    Ok([ftyp, meta, bx(b"mdat", &item)].concat())
}

/// IVF container → the first frame's OBUs (a raw OBU stream passes through) (avif.py `ivf_payload`).
pub fn ivf_payload(data: &[u8]) -> Result<&[u8], Error> {
    if !data.starts_with(b"DKIF") {
        return Ok(data);
    }
    let short = || bad("IVF: truncated");
    let hdr = u16::from_le_bytes(data.get(6..8).ok_or_else(short)?.try_into().unwrap()) as usize;
    let size = u32::from_le_bytes(data.get(hdr..hdr + 4).ok_or_else(short)?.try_into().unwrap()) as usize;
    data.get(hdr + 12..hdr + 12 + size).ok_or_else(short)
}

/// 8-bit RGB (3 or 4 channels: alpha ignored) → planar 10-bit little-endian Y, Cb, Cr, full range,
/// BT.709 matrix: avif.py `rgb_to_yuv444p10`, with NumPy's float32 arithmetic step by step (same values).
pub fn rgb_to_yuv444p10(px: &[u8], c: usize) -> Vec<u8> {
    let n = px.len() / c;
    let mut out = vec![0u8; n * 6];
    let (yp, rest) = out.split_at_mut(n * 2);
    let (up, vp) = rest.split_at_mut(n * 2);
    // Python floats become float32 as NumPy casts them (f64 → f32), not as f32 literals would
    let k = (1.0f64 / 255.0) as f32;
    let (kr, kg, kb, dcb, dcr) = (0.2126f64 as f32, 0.7152f64 as f32, 0.0722f64 as f32, 1.8556f64 as f32, 1.5748f64 as f32);
    let q = |v: f32| -> [u8; 2] { (v.round_ties_even().clamp(0.0, 1023.0) as u16).to_le_bytes() };
    use rayon::prelude::*;
    const CH: usize = 1 << 16;
    yp.par_chunks_mut(CH * 2)
        .zip(up.par_chunks_mut(CH * 2))
        .zip(vp.par_chunks_mut(CH * 2))
        .zip(px.par_chunks(CH * c))
        .for_each(|(((y, u), v), src)| {
            for (i, p) in src.chunks_exact(c).enumerate() {
                let (r, g, b) = (p[0] as f32 * k, p[1] as f32 * k, p[2] as f32 * k);
                let yy = kr * r + kg * g + kb * b;
                let cb = (b - yy) / dcb;
                let cr = (r - yy) / dcr;
                y[i * 2..i * 2 + 2].copy_from_slice(&q(yy * 1023.0));
                u[i * 2..i * 2 + 2].copy_from_slice(&q(cb * 1023.0 + 512.0));
                v[i * 2..i * 2 + 2].copy_from_slice(&q(cr * 1023.0 + 512.0));
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avifdec::decode;

    #[test]
    fn leb_and_ivf() {
        assert_eq!(leb128(&[0x85, 0x01], 0).unwrap(), (133, 2));
        let mut ivf = b"DKIF\0\0\x20\0".to_vec();
        ivf.resize(32, 0);
        ivf.extend_from_slice(&3u32.to_le_bytes());
        ivf.extend_from_slice(&[0; 8]);
        ivf.extend_from_slice(&[7, 8, 9, 10]);
        assert_eq!(ivf_payload(&ivf).unwrap(), &[7, 8, 9]);
        assert_eq!(ivf_payload(&[1, 2]).unwrap(), &[1, 2]);
    }

    #[test]
    fn yuv_general() {
        let (w, h) = (5usize, 3usize);
        let px: Vec<u8> = (0..w * h * 4).map(|i| (i * 37 % 256) as u8).collect();
        let old = rgb_to_yuv444p10(&px, 4);
        let [y, u, v] = rgb_to_yuv(&px, 4, w, h, 10, false);
        let le: Vec<u8> = [y, u, v].concat().iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(le, old);
        let [y, u, v] = rgb_to_yuv(&[255, 255, 255, 0, 0, 0, 255, 0, 0], 3, 3, 1, 8, true);
        assert_eq!((y, u.len(), v.len()), (vec![255, 0, 54], 2, 2));
        assert_eq!(u[0], 128);
        assert_eq!(v[1], 255); // red alone: Cr at the top
    }

    #[test]
    fn quality_scale() {
        assert_eq!((quality_to_cq(100), quality_to_cq(80), quality_to_cq(0), quality_to_cq(150)), (0, 13, 63, 0));
        assert_eq!((auto_alpha_quality(80), auto_alpha_quality(0), auto_alpha_quality(99)), (90, 2, 100));
    }

    #[test]
    fn aom_round_trip() {
        use crate::encode::AvifOpts;
        use serde_json::json;
        let (w, h) = (48usize, 32usize);
        let px: Vec<u8> = (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            [(x * 5) as u8, (y * 7) as u8, ((x + y) * 3) as u8, if x < 24 { 255 } else { (y * 8) as u8 }]
        }).collect();
        let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        for (o, c) in [
            (json!({}), 4),
            (json!({"chroma": "420", "depth": 8, "tune": "ssim", "speed": 9}), 4),
            (json!({"q": 95, "tune": "psnr", "sharpness": 2, "alpha_q": 60}), 4),
            (json!({"q": 70, "chroma": "420"}), 3),
        ] {
            let opts = AvifOpts::from(Some(&o)).unwrap();
            let src = if c == 4 { &px } else { &rgb };
            let data = encode_aom(src, w, h, c, &opts, Some(b"icc!")).unwrap();
            let (img, _) = decode(&data).unwrap();
            assert_eq!((img.w as usize, img.h as usize, img.channels as usize), (w, h, c), "{o}");
            assert_eq!(img.icc.as_deref(), Some(&b"icc!"[..]));
            let err: f64 = img.px.iter().zip(src).map(|(a, b)| (*a as f64 - *b as f64).abs()).sum::<f64>() / src.len() as f64;
            assert!(err < 6.0, "{o}: mean error {err}");
        }
        // alpha quality 100 (auto at q 100): lossless alpha
        let data = encode_aom(&px, w, h, 4, &AvifOpts::from(Some(&json!({"q": 100}))).unwrap(), None).unwrap();
        let (img, _) = decode(&data).unwrap();
        assert!(img.px.chunks_exact(4).zip(px.chunks_exact(4)).all(|(a, b)| a[3] == b[3]));
    }

    #[test]
    fn yuv_neutral() {
        let v = rgb_to_yuv444p10(&[255, 255, 255, 0, 0, 0], 3);
        assert_eq!(&v[0..4], &[0xFF, 0x03, 0, 0]); // Y: 1023, 0
        assert_eq!(&v[4..8], &[0, 2, 0, 2]); // Cb: 512, 512
    }
}

// ---- libaom (fae-aom): colour and, for RGBA, a monochrome alpha item --------------------------------------

/// 8-bit RGB (3 or 4 channels: alpha ignored) → full-range BT.709 Y, Cb, Cr planes of `depth` bits (8 or 10),
/// 4:4:4 or 4:2:0 (the mean of each 2 x 2 block's Cb / Cr, the edge blocks over the pixels there). The same
/// float32 steps as `rgb_to_yuv444p10`: at 10-bit 4:4:4 the same values.
pub fn rgb_to_yuv(px: &[u8], c: usize, w: usize, h: usize, depth: u8, i420: bool) -> [Vec<u16>; 3] {
    use rayon::prelude::*;
    let max = ((1u32 << depth) - 1) as f32;
    let mid = (1u32 << (depth - 1)) as f32;
    let k = (1.0f64 / 255.0) as f32;
    let (kr, kg, kb, dcb, dcr) = (0.2126f64 as f32, 0.7152f64 as f32, 0.0722f64 as f32, 1.8556f64 as f32, 1.5748f64 as f32);
    let q = |v: f32| v.round_ties_even().clamp(0.0, max) as u16;
    let ycc = |i: usize| {
        let p = &px[i * c..i * c + 3];
        let (r, g, b) = (p[0] as f32 * k, p[1] as f32 * k, p[2] as f32 * k);
        let yy = kr * r + kg * g + kb * b;
        (yy, (b - yy) / dcb, (r - yy) / dcr)
    };
    let mut y = vec![0u16; w * h];
    y.par_chunks_mut(w).enumerate().for_each(|(r, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            *o = q(ycc(r * w + x).0 * max);
        }
    });
    let (cw, ch) = if i420 { (w.div_ceil(2), h.div_ceil(2)) } else { (w, h) };
    let (mut u, mut v) = (vec![0u16; cw * ch], vec![0u16; cw * ch]);
    u.par_chunks_mut(cw).zip(v.par_chunks_mut(cw)).enumerate().for_each(|(r, (ur, vr))| {
        for x in 0..cw {
            let (cb, cr) = if !i420 {
                let (_, cb, cr) = ycc(r * w + x);
                (cb, cr)
            } else {
                let (mut sb, mut sr, mut n) = (0f32, 0f32, 0f32);
                for yy in (2 * r)..(2 * r + 2).min(h) {
                    for xx in (2 * x)..(2 * x + 2).min(w) {
                        let (_, cb, cr) = ycc(yy * w + xx);
                        sb += cb;
                        sr += cr;
                        n += 1.0;
                    }
                }
                (sb / n, sr / n)
            };
            ur[x] = q(cb * max + mid);
            vr[x] = q(cr * max + mid);
        }
    });
    [y, u, v]
}

/// The version of the libaom linked in, e.g. "v3.15.3".
pub fn aom_version() -> String {
    aom::version()
}

/// The UI's quality (0..100, 100 best) → aom's quantizer (cq-level 0..63), as libavif maps it.
pub fn quality_to_cq(q: i64) -> u8 {
    ((100 - q.clamp(0, 100)) * 63 + 50).div_euclid(100) as u8
}

/// The alpha's quality when it follows the colour's ("Auto"): a bit higher, 100 at the top end.
pub fn auto_alpha_quality(q: i64) -> i64 {
    let q = q.clamp(0, 100) as f32;
    ((q + 100.0) / 2.0).min(q + q / 4.0 + 2.0).round().min(100.0) as i64
}

/// AVIF through libaom: full-range BT.709 colour (4:4:4 or 4:2:0, 8 or 10 bits) and, for RGBA, a monochrome
/// alpha item of the same depth (lossless at alpha quality 100); colour and alpha encoded side by side.
pub fn encode_aom(px: &[u8], w: usize, h: usize, c: usize, o: &crate::encode::AvifOpts, icc: Option<&[u8]>) -> Result<Vec<u8>, Error> {
    let depth = o.depth as u8;
    let i420 = o.chroma == "420";
    let tune = match o.tune {
        "ssim" => aom::Tune::Ssim,
        "psnr" => aom::Tune::Psnr,
        _ => aom::Tune::Iq,
    };
    let base = aom::Params {
        width: w as u32,
        height: h as u32,
        depth,
        mono: false,
        i420,
        cq: quality_to_cq(o.q),
        lossless: false,
        speed: o.speed as u8,
        tune,
        sharpness: o.sharpness.map(|s| s as u8),
        threads: rayon::current_num_threads() as u32,
        color: true,
    };
    let color = || {
        let [y, u, v] = rgb_to_yuv(px, c, w, h, depth, i420);
        aom::encode(&base, &[&y, &u, &v]).map_err(bad)
    };
    if c != 4 {
        return mux(&color()?, w as u32, h as u32, icc, (1, 13, 1, 1));
    }
    let aq = o.alpha_q.unwrap_or_else(|| auto_alpha_quality(o.q));
    let ap = aom::Params { mono: true, i420: false, color: false, cq: quality_to_cq(aq), lossless: aq >= 100, ..base };
    let alpha = || {
        let a: Vec<u16> = px.chunks_exact(4).map(|p| if depth > 8 { ((p[3] as u16) << 2) | (p[3] as u16 >> 6) } else { p[3] as u16 }).collect();
        aom::encode(&ap, &[&a]).map_err(bad)
    };
    let (color, alpha) = rayon::join(color, alpha);
    mux_alpha(&color?, &alpha?, w as u32, h as u32, icc, (1, 13, 1, 1))
}

/// av1C of a stream: its 4 config bytes + the sequence header OBU; and the item data (no TD / padding).
fn av1c_and_item(stream: &[u8]) -> Result<(Vec<u8>, Vec<u8>, SeqHeader), Error> {
    let obus = split_obus(stream)?;
    let seq = obus.iter().find(|(t, _)| *t == 1).map(|(_, o)| *o).ok_or_else(|| bad("no sequence header in AV1 stream"))?;
    let item: Vec<u8> = obus.iter().filter(|(t, _)| *t != 2 && *t != 15).flat_map(|(_, o)| o.iter().copied()).collect();
    let s = parse_seq_header(seq)?;
    let mut av1c = vec![
        0x81,
        (s.profile << 5) | (s.level & 0x1F),
        (s.tier << 7) | (s.high_bitdepth << 6) | (s.twelve_bit << 5) | (s.mono << 4) | (s.sx << 3) | (s.sy << 2) | (s.csp & 3),
        0,
    ];
    av1c.extend_from_slice(seq);
    Ok((av1c, item, s))
}

/// A still image with an alpha item (auxl, auxC "…:auxiliary:alpha"), colour first in mdat.
pub fn mux_alpha(color: &[u8], alpha: &[u8], width: u32, height: u32, icc: Option<&[u8]>, nclx: (u16, u16, u16, u8)) -> Result<Vec<u8>, Error> {
    let (av1c, item, s) = av1c_and_item(color)?;
    let (av1c_a, item_a, sa) = av1c_and_item(alpha)?;
    let mut ispe = width.to_be_bytes().to_vec();
    ispe.extend_from_slice(&height.to_be_bytes());
    let pixi = |s: &SeqHeader| {
        let ch: u8 = if s.mono != 0 { 1 } else { 3 };
        let mut p = vec![ch];
        p.extend(std::iter::repeat_n(s.depth, ch as usize));
        fbx(b"pixi", 0, 0, &p)
    };
    let mut nclx_p = b"nclx".to_vec();
    nclx_p.extend_from_slice(&nclx.0.to_be_bytes());
    nclx_p.extend_from_slice(&nclx.1.to_be_bytes());
    nclx_p.extend_from_slice(&nclx.2.to_be_bytes());
    nclx_p.push((nclx.3 & 1) << 7);
    let icc = icc.filter(|i| !i.is_empty());
    // 1 ispe, 2 pixi, 3 av1C, 4 colr nclx, [5 colr prof], then the alpha's pixi, av1C, auxC
    let mut props = vec![fbx(b"ispe", 0, 0, &ispe), pixi(&s), bx(b"av1C", &av1c), bx(b"colr", &nclx_p)];
    let mut color_assoc: Vec<(u8, bool)> = vec![(1, false), (2, false), (3, true), (4, false)];
    if let Some(icc) = icc {
        let mut p = b"prof".to_vec();
        p.extend_from_slice(icc);
        props.push(bx(b"colr", &p));
        color_assoc.push((5, false));
    }
    let base = props.len() as u8;
    props.push(pixi(&sa));
    props.push(bx(b"av1C", &av1c_a));
    let mut auxc = b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0".to_vec();
    auxc.splice(0..0, [0u8; 4]);
    props.push(bx(b"auxC", &auxc));
    let alpha_assoc: Vec<(u8, bool)> = vec![(1, false), (base + 1, false), (base + 2, true), (base + 3, true)];
    let mut ipma_p = vec![0, 0, 0, 2];
    for (id, assoc) in [(1u16, &color_assoc), (2u16, &alpha_assoc)] {
        ipma_p.extend_from_slice(&id.to_be_bytes());
        ipma_p.push(assoc.len() as u8);
        ipma_p.extend(assoc.iter().map(|&(idx, ess)| if ess { 0x80 } else { 0 } | idx));
    }
    let iprp = bx(b"iprp", &[bx(b"ipco", &props.concat()), fbx(b"ipma", 0, 0, &ipma_p)].concat());
    let ftyp = bx(b"ftyp", b"avif\0\0\0\0avifmif1miaf");
    let mut hdlr_p = vec![0u8; 4];
    hdlr_p.extend_from_slice(b"pict");
    hdlr_p.extend_from_slice(&[0u8; 13]);
    let hdlr = fbx(b"hdlr", 0, 0, &hdlr_p);
    let pitm = fbx(b"pitm", 0, 0, &[0, 1]);
    let infe = |id: u16| {
        let mut p = id.to_be_bytes().to_vec();
        p.extend_from_slice(&[0, 0]);
        p.extend_from_slice(b"av01\0");
        fbx(b"infe", 2, 0, &p)
    };
    let iinf = fbx(b"iinf", 0, 0, &[&[0u8, 2][..], &infe(1), &infe(2)].concat());
    let iref = fbx(b"iref", 0, 0, &bx(b"auxl", &[0, 2, 0, 1, 0, 1]));
    let build = |offset: u32| {
        let mut p = vec![0x44, 0x00, 0, 2];
        for (id, off, len) in [(1u16, offset, item.len()), (2, offset + item.len() as u32, item_a.len())] {
            p.extend_from_slice(&id.to_be_bytes());
            p.extend_from_slice(&[0, 0, 0, 1]);
            p.extend_from_slice(&off.to_be_bytes());
            p.extend_from_slice(&(len as u32).to_be_bytes());
        }
        let iloc = fbx(b"iloc", 0, 0, &p);
        fbx(b"meta", 0, 0, &[&hdlr[..], &pitm, &iloc, &iinf, &iref, &iprp].concat())
    };
    let meta = build(0);
    let offset = (ftyp.len() + meta.len() + 8) as u32;
    let meta = build(offset);
    Ok([ftyp, meta, bx(b"mdat", &[item, item_a].concat())].concat())
}
