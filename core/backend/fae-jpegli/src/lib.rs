//! jpegli (built from source by build.rs): JPEG encoding, as cjpegli does it, and decoding. The C++ side is
//! src/shim.cc.

use std::ffi::{c_char, c_float, c_int, c_uint, c_void, CStr};

/// How to encode. [`Params::quality`] / [`Params::distance`]: cjpegli's --quality / --distance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    /// 1..=100 (mapped to a distance as cjpegli does); None: `distance`
    pub quality: Option<u8>,
    /// Butteraugli distance, 0..=25 (1: visually lossless)
    pub distance: f32,
    /// 4:2:0 chroma instead of 4:4:4 (cjpegli's default)
    pub subsample420: bool,
    /// 0..=2 (cjpegli's default: 2)
    pub progressive_level: u8,
    /// adaptive quantization (cjpegli's default: on)
    pub adaptive: bool,
    /// the standard libjpeg quantization tables instead of jpegli's
    pub std_tables: bool,
}

impl Params {
    /// cjpegli's defaults at a quality.
    pub fn quality(q: u8) -> Params {
        Params { quality: Some(q.clamp(1, 100)), ..Params::distance(1.0) }
    }

    /// cjpegli's defaults at a distance.
    pub fn distance(d: f32) -> Params {
        Params { quality: None, distance: d, subsample420: false, progressive_level: 2, adaptive: true, std_tables: false }
    }
}

#[repr(C)]
struct CParams {
    width: c_uint,
    height: c_uint,
    components: c_uint,
    quality: c_int,
    distance: c_float,
    subsample420: c_uint,
    progressive_level: c_int,
    no_adaptive: c_uint,
    std_tables: c_uint,
}

#[repr(C)]
struct CImage {
    width: c_uint,
    height: c_uint,
    components: c_uint,
    adobe: c_uint,
    px: *mut u8,
    px_len: usize,
    markers: *mut u8,
    markers_len: usize,
}

extern "C" {
    fn fae_jpegli_encode(p: *const CParams, px: *const u8, icc: *const u8, icc_len: usize, out: *mut *mut u8, out_len: *mut usize, err: *mut c_char, err_len: usize) -> c_int;
    fn fae_jpegli_decode(data: *const u8, len: usize, scale_denom: c_uint, img: *mut CImage, err: *mut c_char, err_len: usize) -> c_int;
    fn fae_jpegli_free(p: *mut c_void);
}

fn take(p: *mut u8, n: usize) -> Vec<u8> {
    if p.is_null() {
        return vec![];
    }
    let v = unsafe { std::slice::from_raw_parts(p, n) }.to_vec();
    unsafe { fae_jpegli_free(p as *mut c_void) };
    v
}

fn err_str(e: &[c_char]) -> String {
    unsafe { CStr::from_ptr(e.as_ptr()) }.to_string_lossy().into_owned()
}

/// Encodes `px`: `w` × `h` pixels of `channels` bytes (3: RGB, 1: grey), rows packed. `icc` (if any) is
/// written as APP2 ICC_PROFILE markers. The JPEG file's bytes.
pub fn encode(px: &[u8], w: usize, h: usize, channels: usize, p: &Params, icc: Option<&[u8]>) -> Result<Vec<u8>, String> {
    if !matches!(channels, 1 | 3) {
        return Err(format!("jpegli: {channels} channels not supported"));
    }
    if w == 0 || h == 0 || w > 65535 || h > 65535 {
        return Err(format!("jpegli: {w} x {h}: not a JPEG size"));
    }
    if px.len() != w * h * channels {
        return Err(format!("jpegli: {} bytes given, {} needed", px.len(), w * h * channels));
    }
    let cp = CParams {
        width: w as c_uint,
        height: h as c_uint,
        components: channels as c_uint,
        quality: p.quality.map_or(0, |q| q.clamp(1, 100) as c_int),
        distance: p.distance.clamp(0.0, 25.0),
        subsample420: p.subsample420 as c_uint,
        progressive_level: p.progressive_level.min(2) as c_int,
        no_adaptive: !p.adaptive as c_uint,
        std_tables: p.std_tables as c_uint,
    };
    let icc = icc.unwrap_or(&[]);
    let (mut out, mut len) = (std::ptr::null_mut::<u8>(), 0usize);
    let mut err = [0 as c_char; 256];
    let r = unsafe { fae_jpegli_encode(&cp, px.as_ptr(), icc.as_ptr(), icc.len(), &mut out, &mut len, err.as_mut_ptr(), err.len()) };
    let data = take(out, len);
    if r != 0 {
        return Err(err_str(&err));
    }
    Ok(data)
}

/// A decoded JPEG.
#[derive(Debug, Clone)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// 3: RGB, 1: grey, 4: CMYK as stored (Adobe files keep theirs inverted: see `adobe`)
    pub channels: u8,
    pub px: Vec<u8>,
    /// the file has an Adobe (APP14) marker
    pub adobe: bool,
    /// the APP1 and APP2 markers in file order: (marker byte, its data)
    pub markers: Vec<(u8, Vec<u8>)>,
}

/// Decodes a JPEG file. `scale_denom` 1, 2, 4 or 8: decoded at that fraction of the size (rounded up), as
/// libjpeg's draft mode.
pub fn decode(data: &[u8], scale_denom: u32) -> Result<Decoded, String> {
    if !matches!(scale_denom, 1 | 2 | 4 | 8) {
        return Err(format!("jpegli: scale 1/{scale_denom} not supported"));
    }
    let mut img = CImage { width: 0, height: 0, components: 0, adobe: 0, px: std::ptr::null_mut(), px_len: 0, markers: std::ptr::null_mut(), markers_len: 0 };
    let mut err = [0 as c_char; 256];
    let r = unsafe { fae_jpegli_decode(data.as_ptr(), data.len(), scale_denom, &mut img, err.as_mut_ptr(), err.len()) };
    if r != 0 {
        return Err(err_str(&err));
    }
    let px = take(img.px, img.px_len);
    let raw = take(img.markers, img.markers_len);
    let mut markers = vec![];
    let mut at = 0;
    while at + 5 <= raw.len() {
        let n = u32::from_le_bytes([raw[at + 1], raw[at + 2], raw[at + 3], raw[at + 4]]) as usize;
        markers.push((raw[at], raw[at + 5..at + 5 + n].to_vec()));
        at += 5 + n;
    }
    Ok(Decoded { width: img.width, height: img.height, channels: img.components as u8, px, adobe: img.adobe != 0, markers })
}
