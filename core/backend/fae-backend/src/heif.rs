//! HEIC / HEIF, in Rust: no library next to the app any more.
//!
//! - zune-heic opens what it can: 8-bit HEVC (iPhone and most phone photos), grids, alpha, greyscale,
//!   4:2:0 / 4:2:2 / 4:4:4, `clap` / `irot` / `imir`, the ICC profile. Its RGB matches libheif's (what the
//!   app used before) to within 1.
//! - heic-rs opens the rest: 10-bit HEVC (cameras' .HIF files), which zune-heic refuses today. Its chroma
//!   upsampling differs from libheif's, so colour edges can come out slightly different; the picture is the
//!   same. Once zune-heic decodes 10-bit, this fallback can go.
//!
//! Both apply the file's rotation / mirroring, so the image comes back upright with no EXIF orientation.
//! The result is 8-bit RGB or RGBA (greyscale is spread to RGB, as libheif did for the app); premultiplied
//! alpha (`prem`) is undone.

use crate::decode::Image;
use crate::{Error, ErrorKind};
use zune_heic::zune_core::bytestream::ZCursor;
use zune_heic::zune_core::colorspace::ColorSpace;
use zune_heic::zune_core::options::DecoderOptions;
use zune_heic::HeifDecoder;

/// The largest side opened (the decoders' own default limits are lower than some cameras' photos).
const MAX_SIDE: usize = 65_535;

fn err(msg: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Failed, format!("HEIC: {msg}"))
}

/// Decode the primary image of a HEIC / HEIF file.
pub fn decode(data: &[u8]) -> Result<Image, Error> {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 255) as u8;
    let opts = DecoderOptions::default()
        .set_num_threads(threads)
        .set_max_width(MAX_SIDE)
        .set_max_height(MAX_SIDE)
        .hvec_set_use_videotoolbox(false);
    let mut d = HeifDecoder::new_with_options(ZCursor::new(data), opts);
    match d.decode() {
        Ok(px) => {
            let (w, h) = (d.width().unwrap_or(0), d.height().unwrap_or(0));
            let cs = d.colorspace().ok_or_else(|| err("no colour space"))?;
            let icc = d.icc_data().cloned();
            let prem = d.is_alpha_premultiplied();
            from_zune(px, w, h, cs, prem, icc)
        }
        Err(first) => {
            // the container was read before the HEVC decoder gave up: keep its ICC profile
            let icc = d.icc_data().cloned();
            fallback(data, icc).map_err(|e| err(format!("{first:?}; heic-rs: {e}")))
        }
    }
}

fn from_zune(px: Vec<u8>, w: usize, h: usize, cs: ColorSpace, prem: bool, icc: Option<Vec<u8>>) -> Result<Image, Error> {
    let n = w * h;
    let (channels, mut px) = match cs {
        ColorSpace::RGB => (3, px),
        ColorSpace::RGBA => (4, px),
        ColorSpace::Luma => (3, px.iter().flat_map(|&v| [v, v, v]).collect()),
        ColorSpace::LumaA => (4, px.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect()),
        other => return Err(err(format!("unexpected colour space {other:?}"))),
    };
    if px.len() != n * channels || n == 0 {
        return Err(err(format!("{w}x{h}: {} bytes decoded", px.len())));
    }
    if prem && channels == 4 {
        unpremultiply(&mut px);
    }
    Ok(Image { w: w as u32, h: h as u32, channels: channels as u8, px, icc, format: "heif" })
}

/// heic-rs, for what zune-heic can't open (10-bit).
fn fallback(data: &[u8], icc: Option<Vec<u8>>) -> Result<Image, String> {
    let info = heic_rs::probe(data).map_err(|e| e.to_string())?;
    let layout = if info.has_alpha { heic_rs::PixelLayout::Rgba8 } else { heic_rs::PixelLayout::Rgb8 };
    let opts = heic_rs::DecodeOptions { layout, max_pixels: Some((MAX_SIDE * MAX_SIDE) as u64), ..Default::default() };
    let im = heic_rs::decode(data, &opts).map_err(|e| e.to_string())?;
    let channels = if info.has_alpha { 4 } else { 3 };
    if im.data.len() != im.width as usize * im.height as usize * channels {
        return Err(format!("{}x{}: {} bytes decoded", im.width, im.height, im.data.len()));
    }
    Ok(Image { w: im.width, h: im.height, channels: channels as u8, px: im.data, icc, format: "heif" })
}

/// Colour divided by alpha (rounded), for files whose colour is premultiplied.
fn unpremultiply(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpremultiplies() {
        let mut px = [64, 128, 0, 128, 10, 20, 30, 255, 5, 5, 5, 0];
        unpremultiply(&mut px);
        assert_eq!(px, [128, 255, 0, 128, 10, 20, 30, 255, 5, 5, 5, 0]);
    }

    #[test]
    fn greyscale_is_spread_to_rgb() {
        let im = from_zune(vec![7, 9], 2, 1, ColorSpace::Luma, false, None).unwrap();
        assert_eq!((im.channels, im.px), (3, vec![7, 7, 7, 9, 9, 9]));
        let im = from_zune(vec![7, 200], 1, 1, ColorSpace::LumaA, false, None).unwrap();
        assert_eq!((im.channels, im.px), (4, vec![7, 7, 7, 200]));
    }

    #[test]
    fn not_heic() {
        assert!(decode(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic").is_err());
    }
}
