//! BMP files and the DIBs inside icons and cursors.
//!
//! Reads every header (OS/2 1.x and 2.x, Windows 3 to V5), 1, 2, 4, 8, 16,
//! 24 and 32 bits per pixel, RLE4, RLE8, OS/2's RLE24, bit fields, and
//! hands an embedded PNG or JPEG to `common`. Alpha follows jspaint's BMP
//! reader: a 16- or 32-bit image has alpha only through an alpha mask (in
//! a V3 or later header, or BI_ALPHABITFIELDS), and a 32-bit BI_RGB image
//! with a 40-byte header is opaque. Where alpha is less certain (BI_RGB
//! with an alpha mask in a long header, an icon's fourth byte), alpha
//! that is zero in every pixel is a writer's
//! leftover, not a picture nobody could see, and is ignored. Pixels an
//! RLE image skips stay transparent, as jspaint and browsers leave them.
//! In an icon, a 32-bit image's fourth byte is its alpha; without alpha,
//! the AND mask makes pixels transparent.
//!
//! Writes 1, 4 and 8 bits with a palette, 24 bits, and 32 bits with alpha
//! (a V5 header with bit fields, which WIC, browsers and jspaint read with
//! their alpha), bottom-up as most programs expect.

use paint_core::editor::Pixels;
use paint_core::quantize;

use super::util::{self, Reader, argb, scale_to_8};
use super::{Error, common};

const BI_RGB: u32 = 0;
const BI_RLE8: u32 = 1;
const BI_RLE4: u32 = 2;
const BI_BITFIELDS: u32 = 3;
const BI_JPEG: u32 = 4;
const BI_PNG: u32 = 5;
const BI_ALPHABITFIELDS: u32 = 6;

/// How a DIB's alpha is read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A BMP file: an alpha mask with bit fields is trusted, even where
    /// every pixel's alpha is zero.
    File,
    /// An icon or cursor image: height doubled, an AND mask after the
    /// colours.
    Icon,
}

struct Info {
    width: u32,
    /// Rows of colour pixels (an icon's header holds twice this).
    height: u32,
    top_down: bool,
    bpp: u16,
    compression: u32,
    /// Red, green, blue, alpha.
    masks: [u32; 4],
    /// Whether the alpha mask applies.
    has_alpha_mask: bool,
    os2: bool,
    palette: Vec<u32>,
    /// Where the pixels start, when nothing says otherwise: after the
    /// header, masks and palette.
    data_at: usize,
}

/// Whether `b` starts like a BMP file.
pub fn sniff(b: &[u8]) -> bool {
    b.len() >= 18
        && &b[..2] == b"BM"
        && matches!(u32::from_le_bytes([b[14], b[15], b[16], b[17]]), 12 | 16..=64 | 108 | 124)
}

/// A BMP file: a 14-byte file header, then a DIB.
pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not a BMP"));
    }
    let offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
    decode_dib(&bytes[14..], offset.checked_sub(14), Mode::File)
}

/// A packed DIB (header, masks, palette, pixels): a BMP file's body or
/// an icon's image. `data_at` is where the pixels start when a file
/// header says so.
pub fn decode_dib(dib: &[u8], data_at: Option<usize>, mode: Mode) -> Result<Pixels, Error> {
    let info = parse(dib, mode)?;
    let stride = (info.width as usize * usize::from(info.bpp)).div_ceil(32) * 4;
    let need = stride * info.height as usize;
    let at = match data_at {
        Some(at) if at >= info.data_at && at < dib.len() => at,
        _ => info.data_at,
    };
    let data = &dib[at.min(dib.len())..];
    let mut img = util::blank(info.width, info.height)?;
    match (info.compression, info.bpp) {
        (BI_JPEG | BI_PNG, _) if !info.os2 => {
            let inner = common::decode(data)?;
            if (inner.width, inner.height) != (info.width, info.height) {
                return Err(Error::Bad("embedded image size"));
            }
            return Ok(inner);
        }
        (BI_RLE8, 8) | (BI_RLE4, 4) => rle(&info, data, &mut img, |r| r.u8().map(u32::from))?,
        (BI_JPEG, 24) if info.os2 => rle(&info, data, &mut img, |r| {
            let b = r.take(3)?;
            Ok(argb(255, b[2], b[1], b[0]))
        })?,
        (BI_RGB, 1 | 2 | 4 | 8) => indexed(&info, data, stride, &mut img)?,
        (BI_RGB | BI_BITFIELDS | BI_ALPHABITFIELDS, 16 | 24 | 32) => direct(&info, data, stride, &mut img, mode)?,
        _ => return Err(Error::Bad("BMP compression")),
    }
    if mode == Mode::Icon {
        apply_and_mask(&info, data.get(need..).unwrap_or(&[]), &mut img);
    }
    Ok(img)
}

fn parse(dib: &[u8], mode: Mode) -> Result<Info, Error> {
    let mut r = Reader::new(dib);
    let size = r.u32le()?;
    let (width, height, bpp, compression, colours_used, os2);
    match size {
        12 => {
            width = i32::from(r.u16le()?);
            height = i32::from(r.u16le()?);
            r.skip(2)?;
            bpp = r.u16le()?;
            compression = BI_RGB;
            colours_used = 0;
            os2 = true;
        }
        16..=64 | 108 | 124 => {
            os2 = !matches!(size, 40 | 52 | 56 | 108 | 124);
            width = r.i32le()?;
            height = r.i32le()?;
            r.skip(2)?;
            bpp = r.u16le()?;
            let field = |at: usize| -> Result<u32, Error> {
                if size as usize >= at + 4 { Reader::at(dib, at).u32le() } else { Ok(0) }
            };
            compression = field(16)?;
            colours_used = field(32)?;
            if os2 && compression == BI_BITFIELDS {
                // OS/2's Huffman 1D (fax) coding.
                return Err(Error::Bad("OS/2 Huffman"));
            }
        }
        _ => return Err(Error::Bad("BMP header size")),
    }
    let size = size as usize;
    if dib.len() < size {
        return Err(Error::Bad("truncated"));
    }
    if width <= 0 || height == 0 || height == i32::MIN {
        return Err(Error::Bad("BMP size"));
    }
    let top_down = height < 0;
    let mut height = height.unsigned_abs();
    if mode == Mode::Icon {
        height /= 2;
    }
    let mut masks = [0u32; 4];
    let mut has_alpha_mask = false;
    let mut at = size;
    match bpp {
        16 => masks = [0x7C00, 0x03E0, 0x001F, 0],
        32 => masks = [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0],
        _ => {}
    }
    if !os2 && matches!(bpp, 16 | 32) {
        let header_mask = |i: usize| Reader::at(dib, 40 + 4 * i).u32le();
        if matches!(compression, BI_BITFIELDS | BI_ALPHABITFIELDS) {
            // A 40-byte header is followed by the masks; a longer one
            // holds them.
            let n = if compression == BI_ALPHABITFIELDS { 4 } else { 3 };
            for (i, m) in masks.iter_mut().enumerate().take(n) {
                *m = header_mask(i)?;
            }
            if size == 40 {
                at += 4 * n;
            }
            if size >= 56 {
                masks[3] = header_mask(3)?;
            }
            has_alpha_mask = masks[3] != 0;
        } else if size >= 56 && bpp == 32 {
            // BI_RGB with an alpha mask in a long header: honoured, as
            // jspaint's reader and the writers that set it intend.
            masks[3] = header_mask(3)?;
            has_alpha_mask = masks[3] != 0;
        }
    }
    let entry = if size == 12 { 3 } else { 4 };
    let count = if bpp <= 8 {
        let n = if colours_used == 0 { 1usize << bpp } else { (colours_used as usize).min(256) };
        n.min(dib.len().saturating_sub(at) / entry)
    } else {
        // An optional palette for displays with few colours: skipped.
        (colours_used as usize).min(256)
    };
    let mut palette = Vec::with_capacity(count);
    for i in 0..count {
        let p = at + i * entry;
        let b = dib.get(p..p + 3).ok_or(Error::Bad("truncated palette"))?;
        palette.push(argb(255, b[2], b[1], b[0]));
    }
    at += count * entry;
    if bpp > 8 {
        palette.clear();
    }
    if (width as u64) * u64::from(height) > util::MAX_PIXELS {
        return Err(Error::TooLarge);
    }
    Ok(Info {
        width: width as u32,
        height,
        top_down,
        bpp,
        compression,
        masks,
        has_alpha_mask,
        os2,
        palette,
        data_at: at,
    })
}

/// The image row that the `i`-th stored row is.
fn row_of(info: &Info, i: usize) -> usize {
    if info.top_down { i } else { info.height as usize - 1 - i }
}

/// The stored rows, each at least as long as the pixels need: the last
/// row may lack its padding.
fn rows<'a>(info: &Info, data: &'a [u8], stride: usize) -> Result<impl Iterator<Item = (usize, &'a [u8])>, Error> {
    let used = (info.width as usize * usize::from(info.bpp)).div_ceil(8);
    let h = info.height as usize;
    if data.len() < (h - 1) * stride + used {
        return Err(Error::Bad("truncated pixels"));
    }
    Ok((0..h).map(move |i| (i, &data[i * stride..(i * stride + stride).min(data.len())])))
}

fn indexed(info: &Info, data: &[u8], stride: usize, img: &mut Pixels) -> Result<(), Error> {
    let w = info.width as usize;
    let bpp = usize::from(info.bpp);
    let per_byte = 8 / bpp;
    let mask = ((1u16 << bpp) - 1) as u8;
    for (i, row) in rows(info, data, stride)? {
        let out = &mut img.pixels[row_of(info, i) * w..][..w];
        for (x, o) in out.iter_mut().enumerate() {
            let byte = row[x / per_byte];
            let shift = 8 - bpp * (x % per_byte + 1);
            let index = usize::from((byte >> shift) & mask);
            *o = info.palette.get(index).copied().unwrap_or(0xFF00_0000);
        }
    }
    Ok(())
}

/// One channel of a 16- or 32-bit pixel through its mask, as a byte.
fn channel(px: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    scale_to_8((px & mask) >> shift, bits)
}

fn direct(info: &Info, data: &[u8], stride: usize, img: &mut Pixels, mode: Mode) -> Result<(), Error> {
    let w = info.width as usize;
    let [mr, mg, mb, ma] = info.masks;
    // An icon's 32-bit BI_RGB image keeps its alpha in the fourth byte.
    let icon_alpha = mode == Mode::Icon && info.bpp == 32 && info.compression == BI_RGB;
    let ma = if icon_alpha { 0xFF00_0000 } else { ma };
    let use_alpha = icon_alpha || info.has_alpha_mask;
    for (i, row) in rows(info, data, stride)? {
        let out = &mut img.pixels[row_of(info, i) * w..][..w];
        for (x, o) in out.iter_mut().enumerate() {
            *o = match info.bpp {
                24 => argb(255, row[3 * x + 2], row[3 * x + 1], row[3 * x]),
                16 => {
                    let px = u32::from(u16::from_le_bytes([row[2 * x], row[2 * x + 1]]));
                    let a = if use_alpha { channel(px, ma) } else { 255 };
                    argb(a, channel(px, mr), channel(px, mg), channel(px, mb))
                }
                _ => {
                    let px = u32::from_le_bytes([row[4 * x], row[4 * x + 1], row[4 * x + 2], row[4 * x + 3]]);
                    let a = if use_alpha { channel(px, ma) } else { 255 };
                    argb(a, channel(px, mr), channel(px, mg), channel(px, mb))
                }
            };
        }
    }
    let trusted = mode == Mode::File && info.compression != BI_RGB;
    if use_alpha && !trusted && img.pixels.iter().all(|&p| p >> 24 == 0) {
        for p in &mut img.pixels {
            *p |= 0xFF00_0000;
        }
    }
    Ok(())
}

/// RLE4, RLE8 or RLE24: runs and literal stretches of pixels, ended by
/// end-of-line, end-of-bitmap and delta escapes. `value` reads a run's
/// value (RLE4's byte carries two palette indices) and each literal of
/// RLE8 and RLE24: a palette index or a colour. RLE4's literals are
/// nibbles, read here without `value`.
fn rle(
    info: &Info,
    data: &[u8],
    img: &mut Pixels,
    value: impl Fn(&mut Reader) -> Result<u32, Error>,
) -> Result<(), Error> {
    let (w, h) = (info.width as usize, info.height as usize);
    let rle4 = info.compression == BI_RLE4;
    let colour = |v: u32| -> u32 {
        if info.bpp == 24 { v } else { info.palette.get(v as usize).copied().unwrap_or(0xFF00_0000) }
    };
    let (mut x, mut y) = (0usize, 0usize);
    let put = |img: &mut Pixels, x: &mut usize, y: usize, c: u32| {
        if *x < w && y < h {
            let row = if info.top_down { y } else { h - 1 - y };
            img.pixels[row * w + *x] = c;
        }
        *x += 1;
    };
    let mut r = Reader::new(data);
    while r.remaining() >= 2 && y < h {
        let n = r.u8()?;
        if n > 0 {
            let v = value(&mut r)?;
            for i in 0..usize::from(n) {
                let c = if rle4 { if i % 2 == 0 { v >> 4 } else { v & 15 } } else { v };
                put(img, &mut x, y, colour(c));
            }
            continue;
        }
        match r.u8()? {
            0 => {
                x = 0;
                y += 1;
            }
            1 => break,
            2 => {
                x += usize::from(r.u8()?);
                y += usize::from(r.u8()?);
            }
            n => {
                let n = usize::from(n);
                let start = r.pos;
                if rle4 {
                    for i in 0..n {
                        let byte = Reader::at(data, start + i / 2).u8()?;
                        let c = if i % 2 == 0 { byte >> 4 } else { byte & 15 };
                        put(img, &mut x, y, colour(u32::from(c)));
                    }
                    r.pos = start + n.div_ceil(2);
                } else {
                    for _ in 0..n {
                        let c = value(&mut r)?;
                        put(img, &mut x, y, colour(c));
                    }
                }
                // Literal stretches end on a 16-bit boundary.
                if (r.pos - start) % 2 == 1 {
                    r.pos += 1;
                }
            }
        }
    }
    Ok(())
}

/// Makes transparent the pixels an icon's AND mask covers, where the
/// image has no alpha of its own.
fn apply_and_mask(info: &Info, mask: &[u8], img: &mut Pixels) {
    if img.pixels.iter().any(|&p| p >> 24 != 255) {
        return;
    }
    let w = info.width as usize;
    let stride = w.div_ceil(32) * 4;
    for i in 0..info.height as usize {
        let Some(row) = mask.get(i * stride..i * stride + w.div_ceil(8)) else { return };
        let out = &mut img.pixels[row_of(info, i) * w..][..w];
        for (x, o) in out.iter_mut().enumerate() {
            if row[x / 8] & (0x80 >> (x % 8)) != 0 {
                *o = 0;
            }
        }
    }
}

/// 3780 pixels per metre: 96 dots per inch, what Windows writes.
const PPM: u32 = 3780;

fn info_header(w: u32, h: i32, bpp: u16, colours: u32, image_size: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity(40);
    v.extend_from_slice(&40u32.to_le_bytes());
    v.extend_from_slice(&(w as i32).to_le_bytes());
    v.extend_from_slice(&h.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&bpp.to_le_bytes());
    v.extend_from_slice(&BI_RGB.to_le_bytes());
    v.extend_from_slice(&image_size.to_le_bytes());
    v.extend_from_slice(&PPM.to_le_bytes());
    v.extend_from_slice(&PPM.to_le_bytes());
    v.extend_from_slice(&colours.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v
}

/// A V5 header for 32-bit pixels with alpha, in sRGB.
fn v5_header(w: u32, h: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity(124);
    v.extend_from_slice(&124u32.to_le_bytes());
    v.extend_from_slice(&(w as i32).to_le_bytes());
    v.extend_from_slice(&(h as i32).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&32u16.to_le_bytes());
    v.extend_from_slice(&BI_BITFIELDS.to_le_bytes());
    v.extend_from_slice(&(w * h * 4).to_le_bytes());
    v.extend_from_slice(&PPM.to_le_bytes());
    v.extend_from_slice(&PPM.to_le_bytes());
    v.extend_from_slice(&[0; 8]);
    for m in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000] {
        v.extend_from_slice(&m.to_le_bytes());
    }
    // LCS_sRGB: the endpoints and gamma that follow are ignored, so zero.
    v.extend_from_slice(b"BGRs");
    v.extend_from_slice(&[0; 36 + 12]);
    // LCS_GM_IMAGES, no profile.
    v.extend_from_slice(&4u32.to_le_bytes());
    v.extend_from_slice(&[0; 12]);
    debug_assert_eq!(v.len(), 124);
    v
}

/// A file header in front of a DIB whose pixels start `data_at` bytes in.
fn with_file_header(dib: Vec<u8>, data_at: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(14 + dib.len());
    v.extend_from_slice(b"BM");
    v.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    v.extend_from_slice(&[0; 4]);
    v.extend_from_slice(&((14 + data_at) as u32).to_le_bytes());
    v.extend(dib);
    v
}

/// Rows bottom-up, each padded to four bytes.
fn bottom_up(img: &Pixels, row_bytes: usize, mut write: impl FnMut(&[u32], &mut Vec<u8>)) -> Vec<u8> {
    let stride = row_bytes.div_ceil(4) * 4;
    let mut out = Vec::with_capacity(stride * img.height as usize);
    for row in img.pixels.chunks_exact(img.width as usize).rev() {
        let start = out.len();
        write(row, &mut out);
        out.resize(start + stride, 0);
    }
    out
}

/// A 1-, 4- or 8-bit BMP of an opaque image, its palette from the
/// quantiser.
pub fn encode_indexed(img: &Pixels, bits: u16) -> Vec<u8> {
    let q = quantize::quantize(&img.pixels, 1 << bits);
    let mut palette = q.palette;
    if bits == 1 && palette.len() == 1 {
        // A monochrome bitmap has two colours.
        palette.push(if palette[0] & 0xFF_FFFF == 0 { 0xFFFF_FFFF } else { 0xFF00_0000 });
    }
    let w = img.width as usize;
    let indices =
        Pixels { width: img.width, height: img.height, pixels: q.indices.iter().map(|&i| u32::from(i)).collect() };
    let per_byte = 8 / usize::from(bits);
    let pixels = bottom_up(&indices, (w * usize::from(bits)).div_ceil(8), |row, out| {
        for chunk in row.chunks(per_byte) {
            let mut byte = 0u8;
            for (j, &i) in chunk.iter().enumerate() {
                byte |= (i as u8) << (8 - usize::from(bits) * (j + 1));
            }
            out.push(byte);
        }
    });
    let mut dib = info_header(img.width, img.height as i32, bits, palette.len() as u32, pixels.len() as u32);
    for c in &palette {
        dib.extend_from_slice(&[*c as u8, (*c >> 8) as u8, (*c >> 16) as u8, 0]);
    }
    let data_at = dib.len();
    dib.extend(pixels);
    with_file_header(dib, data_at)
}

/// A 24-bit BMP; alpha is dropped.
pub fn encode_24(img: &Pixels) -> Vec<u8> {
    let pixels = bottom_up(img, img.width as usize * 3, |row, out| {
        for &c in row {
            out.extend_from_slice(&[c as u8, (c >> 8) as u8, (c >> 16) as u8]);
        }
    });
    let mut dib = info_header(img.width, img.height as i32, 24, 0, pixels.len() as u32);
    let data_at = dib.len();
    dib.extend(pixels);
    with_file_header(dib, data_at)
}

/// A packed V5 DIB with alpha: the body of a 32-bit BMP.
pub fn dib_v5(img: &Pixels) -> Vec<u8> {
    let mut dib = v5_header(img.width, img.height);
    let pixels = bottom_up(img, img.width as usize * 4, |row, out| out.extend_from_slice(common::as_bytes(row)));
    dib.extend(pixels);
    dib
}

/// A 32-bit BMP with alpha.
pub fn encode_32(img: &Pixels) -> Vec<u8> {
    with_file_header(dib_v5(img), 124)
}

/// An icon or cursor entry's DIB: 32-bit with alpha, then the AND mask
/// (set where a pixel is fully transparent) for programs that ignore
/// alpha.
pub fn icon_dib(img: &Pixels) -> Vec<u8> {
    let w = img.width as usize;
    let colours = bottom_up(img, w * 4, |row, out| out.extend_from_slice(common::as_bytes(row)));
    let mask = bottom_up(img, w.div_ceil(8), |row, out| {
        for chunk in row.chunks(8) {
            let mut byte = 0u8;
            for (j, &c) in chunk.iter().enumerate() {
                if c >> 24 == 0 {
                    byte |= 0x80 >> j;
                }
            }
            out.push(byte);
        }
    });
    let mut dib = info_header(img.width, 2 * img.height as i32, 32, 0, (colours.len() + mask.len()) as u32);
    dib.extend(colours);
    dib.extend(mask);
    dib
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: u32, h: u32, f: impl Fn(u32, u32) -> u32) -> Pixels {
        let pixels = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect();
        Pixels { width: w, height: h, pixels }
    }

    /// Builds a BMP file from a header's fields and the pixel bytes.
    fn file(header: &[u8], extra: &[u8], pixels: &[u8]) -> Vec<u8> {
        let mut dib = header.to_vec();
        dib.extend_from_slice(extra);
        let at = dib.len();
        dib.extend_from_slice(pixels);
        with_file_header(dib, at)
    }

    fn header(size: u32, w: i32, h: i32, bpp: u16, compression: u32, colours: u32) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&size.to_le_bytes());
        v.extend_from_slice(&w.to_le_bytes());
        v.extend_from_slice(&h.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&bpp.to_le_bytes());
        v.extend_from_slice(&compression.to_le_bytes());
        v.extend_from_slice(&[0; 12]);
        v.extend_from_slice(&colours.to_le_bytes());
        v.extend_from_slice(&0u32.to_le_bytes());
        v.resize(size as usize, 0);
        v
    }

    #[test]
    fn rle8_runs_literals_and_skipped_pixels() {
        // 4 x 2, bottom-up: row 0 (bottom) a run of 3 then end of line;
        // row 1 a literal of 3 (padded) then end of bitmap.
        let pal = [0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0];
        let data = [3, 1, 0, 0, 0, 3, 0, 1, 2, 0, 0, 1];
        let b = file(&header(40, 4, 2, 8, BI_RLE8, 3), &pal, &data);
        let p = decode(&b).unwrap();
        let (red, green, blue) = (0xFFFF_0000, 0xFF00_FF00, 0xFF00_00FF);
        assert_eq!(p.pixels, vec![red, green, blue, 0, green, green, green, 0]);
    }

    #[test]
    fn rle4_nibbles() {
        let pal = [0, 0, 0, 0, 255, 255, 255, 0];
        // A run of 5 alternating 1, 0; a literal of 3: 0, 1, 1.
        let data = [5, 0x10, 0, 3, 0x01, 0x10, 0, 1];
        let b = file(&header(40, 8, 1, 4, BI_RLE4, 2), &pal, &data);
        let p = decode(&b).unwrap();
        let (k, w) = (0xFF00_0000, 0xFFFF_FFFF);
        assert_eq!(p.pixels, vec![w, k, w, k, w, k, w, w]);
    }

    #[test]
    fn os2_core_header_and_2_bit() {
        // BITMAPCOREHEADER, 2 bits, palette of 3-byte entries.
        let mut h = Vec::new();
        h.extend_from_slice(&12u32.to_le_bytes());
        h.extend_from_slice(&3u16.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&2u16.to_le_bytes());
        let pal = [0, 0, 0, 0, 0, 255, 0, 255, 0, 255, 0, 0];
        let b = file(&h, &pal, &[0b0001_1011, 0, 0, 0]);
        let p = decode(&b).unwrap();
        assert_eq!(p.pixels, vec![0xFF00_0000, 0xFFFF_0000, 0xFF00_FF00]);
    }

    #[test]
    fn bitfields_16_bit_with_alpha() {
        // A V3 header (56 bytes) with 4-4-4-4 masks.
        let mut h = header(56, 2, 1, 16, BI_BITFIELDS, 0);
        for (i, m) in [0x0F00u32, 0x00F0, 0x000F, 0xF000].iter().enumerate() {
            h[40 + 4 * i..44 + 4 * i].copy_from_slice(&m.to_le_bytes());
        }
        let b = file(&h, &[], &[0x0F, 0x8F, 0xF0, 0x00]);
        let p = decode(&b).unwrap();
        assert_eq!(p.pixels, vec![0x88FF_0000 | 0xFF, 0x0000_FF00]);
    }

    /// 5-6-5 masks leave the alpha mask empty, so `scale_to_8` gets 0 bits
    /// inside the pixel loop (see its comment).
    #[test]
    fn sixteen_bit_565_bitmaps_decode() {
        let (w, h) = (37u32, 5u32);
        // Every alpha, colour under it; the file keeps 5, 6 and 5 bits.
        let source = img(w, h, |x, y| ((x * 7 + y * 31) % 256) << 24 | (x * 0x0001_0307 + y * 0x0007_0503) & 0xFF_FFFF);
        let mut pixels = Vec::new();
        // Bottom-up, each row padded from 74 bytes to 76.
        for row in source.pixels.chunks(w as usize).rev() {
            for &c in row {
                let v = ((c >> 8) & 0xF800) | ((c >> 5) & 0x7E0) | ((c >> 3) & 0x1F);
                pixels.extend_from_slice(&(v as u16).to_le_bytes());
            }
            pixels.extend_from_slice(&[0, 0]);
        }
        let masks: Vec<u8> = [0xF800u32, 0x07E0, 0x001F].iter().flat_map(|m| m.to_le_bytes()).collect();
        let p = decode(&file(&header(40, w as i32, h as i32, 16, BI_BITFIELDS, 0), &masks, &pixels)).unwrap();
        // The bits kept, repeated into the bits dropped.
        let want: Vec<u32> = source
            .pixels
            .iter()
            .map(|&c| {
                let (r, g, b) = ((c >> 16) & 0xF8, (c >> 8) & 0xFC, c & 0xF8);
                0xFF00_0000 | ((r | r >> 5) << 16) | ((g | g >> 6) << 8) | (b | b >> 5)
            })
            .collect();
        assert_eq!((p.width, p.height), (w, h));
        assert_eq!(p.pixels, want);
    }

    #[test]
    fn rgb_32_bit_is_opaque_and_all_zero_alpha_is_ignored() {
        let px = [1, 2, 3, 0, 4, 5, 6, 77];
        let p = decode(&file(&header(40, 2, 1, 32, BI_RGB, 0), &[], &px)).unwrap();
        assert_eq!(p.pixels, vec![0xFF03_0201, 0xFF06_0504]);
        // A V5 header's alpha mask applies, unless every alpha is zero.
        let mut h = v5_header(2, 1);
        h[16..20].copy_from_slice(&BI_RGB.to_le_bytes());
        let p = decode(&file(&h, &[], &px)).unwrap();
        assert_eq!(p.pixels, vec![0x0003_0201, 0x4D06_0504]);
        let p = decode(&file(&h, &[], &[1, 2, 3, 0, 4, 5, 6, 0])).unwrap();
        assert_eq!(p.pixels, vec![0xFF03_0201, 0xFF06_0504]);
    }

    #[test]
    fn written_files_read_back() {
        let colours = [0xFF00_0000, 0xFFFF_FFFF, 0xFFFF_0000, 0xFF00_80FF];
        for (w, h) in [(1, 1), (7, 3), (33, 2)] {
            let few = img(w, h, |x, y| colours[((x + 2 * y) % 4) as usize]);
            assert_eq!(decode(&encode_indexed(&few, 4)).unwrap(), few);
            assert_eq!(decode(&encode_indexed(&few, 8)).unwrap(), few);
            assert_eq!(decode(&encode_24(&few)).unwrap(), few);
            let two = img(w, h, |x, y| colours[((x + y) % 2) as usize]);
            assert_eq!(decode(&encode_indexed(&two, 1)).unwrap(), two);
            let alpha = img(w, h, |x, y| ((x * 40 + y + 1) % 256) << 24 | 0x12_3456);
            let alpha =
                Pixels { pixels: alpha.pixels.iter().map(|&p| if p >> 24 == 0 { 0 } else { p }).collect(), ..alpha };
            assert_eq!(decode(&encode_32(&alpha)).unwrap(), alpha);
            assert_eq!(decode_dib(&dib_v5(&alpha), None, Mode::File).unwrap(), alpha);
            assert_eq!(decode_dib(&icon_dib(&alpha), None, Mode::Icon).unwrap(), alpha);
        }
        // One colour in a monochrome bitmap: a second is added.
        let one = img(3, 3, |_, _| 0xFF00_0000);
        let b = encode_indexed(&one, 1);
        assert_eq!(u32::from_le_bytes([b[46], b[47], b[48], b[49]]), 2);
        assert_eq!(decode(&b).unwrap(), one);
    }

    #[test]
    fn icon_and_mask_without_alpha() {
        // 24-bit 2 x 1 icon image, the second pixel masked.
        let mut dib = header(40, 2, 2, 24, BI_RGB, 0);
        dib.extend_from_slice(&[1, 2, 3, 4, 5, 6, 0, 0]);
        dib.extend_from_slice(&[0b0100_0000, 0, 0, 0]);
        let p = decode_dib(&dib, None, Mode::Icon).unwrap();
        assert_eq!(p.pixels, vec![0xFF03_0201, 0]);
    }

    #[test]
    fn damaged_files_fail() {
        let good = encode_24(&img(5, 5, |x, _| x));
        assert!(decode(&good[..good.len() - 20]).is_err());
        assert!(decode(&good[..30]).is_err());
        let mut huge = good.clone();
        huge[18..22].copy_from_slice(&100_000i32.to_le_bytes());
        huge[22..26].copy_from_slice(&100_000i32.to_le_bytes());
        assert!(matches!(decode(&huge), Err(Error::TooLarge)));
    }
}
