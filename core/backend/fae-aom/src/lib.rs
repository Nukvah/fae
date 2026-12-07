//! libaom's AV1 encoder (built from source by build.rs), one still picture at a time: all-intra, constant
//! quality (end-usage q), full range. The C side is src/shim.c.

use std::ffi::{c_char, c_int, c_uint, c_ushort, CStr};

/// libaom's tunings offered (AOM_TUNE_*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tune {
    Psnr = 0,
    Ssim = 1,
    /// "Image Quality": libaom's tune for still images (it also sets its own sharpness, quantizer matrices,
    /// delta-q, chroma delta-q, CDEF)
    Iq = 10,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Params {
    pub width: u32,
    pub height: u32,
    /// 8 or 10
    pub depth: u8,
    /// one plane (an alpha channel): monochrome AV1
    pub mono: bool,
    /// 4:2:0 instead of 4:4:4 (colour only)
    pub i420: bool,
    /// quantizer 0..=63 (aom's cq-level)
    pub cq: u8,
    /// lossless (cq ignored)
    pub lossless: bool,
    /// cpu-used 0..=9: lower is slower and smaller
    pub speed: u8,
    pub tune: Tune,
    /// 0..=7; None: the tune's own (IQ: up to 7, adaptive; the others 0)
    pub sharpness: Option<u8>,
    pub threads: u32,
    /// tag the stream as BT.709 primaries, sRGB transfer, BT.709 matrix (colour planes)
    pub color: bool,
}

#[repr(C)]
struct CParams {
    width: c_uint,
    height: c_uint,
    depth: c_uint,
    mono: c_uint,
    i420: c_uint,
    cq: c_uint,
    lossless: c_uint,
    speed: c_uint,
    tune: c_uint,
    sharpness: c_int,
    threads: c_uint,
    color: c_uint,
}

extern "C" {
    fn fae_aom_encode(p: *const CParams, planes: *const *const c_ushort, out: *mut *mut u8, out_len: *mut usize, err: *mut c_char, err_len: usize) -> c_int;
    fn fae_aom_free(p: *mut u8);
    fn fae_aom_version() -> *const c_char;
}

/// libaom's version, e.g. "v3.15.3".
pub fn version() -> String {
    unsafe { CStr::from_ptr(fae_aom_version()) }.to_string_lossy().into_owned()
}

/// The (width, height) of plane `i` (0: Y; 1, 2: chroma).
pub fn plane_size(p: &Params, i: usize) -> (usize, usize) {
    let (w, h) = (p.width as usize, p.height as usize);
    if i > 0 && p.i420 {
        (w.div_ceil(2), h.div_ceil(2))
    } else {
        (w, h)
    }
}

/// Encodes one still picture: `planes` = [Y] (mono) or [Y, Cb, Cr], tightly packed samples of `depth` bits.
/// The AV1 OBU stream (temporal delimiter, sequence header, frame).
pub fn encode(p: &Params, planes: &[&[u16]]) -> Result<Vec<u8>, String> {
    let n = if p.mono { 1 } else { 3 };
    if planes.len() != n {
        return Err(format!("libaom: {} planes given, {n} needed", planes.len()));
    }
    if p.width == 0 || p.height == 0 {
        return Err("libaom: empty image".into());
    }
    if !matches!(p.depth, 8 | 10) {
        return Err(format!("libaom: {}-bit not supported", p.depth));
    }
    for (i, pl) in planes.iter().enumerate() {
        let (w, h) = plane_size(p, i);
        if pl.len() != w * h {
            return Err(format!("libaom: plane {i} has {} samples, {} needed", pl.len(), w * h));
        }
    }
    let cp = CParams {
        width: p.width,
        height: p.height,
        depth: p.depth as c_uint,
        mono: p.mono as c_uint,
        i420: (p.i420 && !p.mono) as c_uint,
        cq: p.cq.min(63) as c_uint,
        lossless: p.lossless as c_uint,
        speed: p.speed.min(9) as c_uint,
        tune: p.tune as c_uint,
        sharpness: p.sharpness.map_or(-1, |s| s.min(7) as c_int),
        threads: p.threads.max(1),
        color: (p.color && !p.mono) as c_uint,
    };
    let mut ptrs = [std::ptr::null::<c_ushort>(); 3];
    for (i, pl) in planes.iter().enumerate() {
        ptrs[i] = pl.as_ptr();
    }
    let (mut out, mut len) = (std::ptr::null_mut::<u8>(), 0usize);
    let mut err = [0 as c_char; 512];
    let r = unsafe { fae_aom_encode(&cp, ptrs.as_ptr(), &mut out, &mut len, err.as_mut_ptr(), err.len()) };
    if r != 0 {
        return Err(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned());
    }
    let v = unsafe { std::slice::from_raw_parts(out, len) }.to_vec();
    unsafe { fae_aom_free(out) };
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(w: u32, h: u32) -> Params {
        Params { width: w, height: h, depth: 10, mono: false, i420: false, cq: 20, lossless: false, speed: 9, tune: Tune::Iq,
                 sharpness: None, threads: 4, color: true }
    }

    #[test]
    fn encodes_444_420_mono() {
        let (w, h) = (37u32, 21u32);
        let n = (w * h) as usize;
        let y: Vec<u16> = (0..n).map(|i| (i % 1024) as u16).collect();
        let c = vec![512u16; n];
        let s = encode(&params(w, h), &[&y, &c, &c]).unwrap();
        assert!(s.len() > 10);
        let p = Params { i420: true, depth: 8, ..params(w, h) };
        let (cw, ch) = plane_size(&p, 1);
        assert_eq!((cw, ch), (19, 11));
        let y8: Vec<u16> = y.iter().map(|v| v >> 2).collect();
        let c8 = vec![128u16; cw * ch];
        assert!(encode(&p, &[&y8, &c8, &c8]).is_ok());
        let m = Params { mono: true, lossless: true, color: false, ..params(w, h) };
        encode(&m, &[&y]).unwrap();
        assert!(encode(&m, &[&y, &c]).is_err());
        assert!(version().starts_with('v') || version().starts_with('3'));
    }
}
