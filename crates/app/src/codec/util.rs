//! Pixel helpers shared by the decoders and encoders: allocation within
//! the size cap, a bounds-checked byte reader, orientation, alpha and
//! high-dynamic-range conversions.

use paint_core::editor::Pixels;

use super::Error;

/// The most pixels a decoded image may have: 2^28, a browser canvas's
/// limit and so jspaint's. Decoders check a header's size against it
/// before allocating, so a damaged or hostile header cannot ask for
/// gigabytes.
pub const MAX_PIXELS: u64 = 1 << 28;

/// A zeroed (transparent) buffer for a `w` x `h` image; `Bad` when a
/// side is 0, `TooLarge` over the pixel cap or when memory runs out. The
/// allocation is fallible (`try_reserve_exact`): an infallible one that
/// failed would abort the process.
pub fn alloc(w: u32, h: u32) -> Result<Vec<u32>, Error> {
    if w == 0 || h == 0 {
        return Err(Error::Bad("empty image"));
    }
    if u64::from(w) * u64::from(h) > MAX_PIXELS || w > i32::MAX as u32 || h > i32::MAX as u32 {
        return Err(Error::TooLarge);
    }
    let n = w as usize * h as usize;
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| Error::TooLarge)?;
    v.resize(n, 0);
    Ok(v)
}

/// A blank image of `w` x `h`.
pub fn blank(w: u32, h: u32) -> Result<Pixels, Error> {
    Ok(Pixels { width: w, height: h, pixels: alloc(w, h)? })
}

/// Reads little- and big-endian numbers from a byte slice; every read past
/// the end is `Error::Bad`, so a truncated file fails instead of panicking.
#[derive(Clone)]
pub struct Reader<'a> {
    pub bytes: &'a [u8],
    pub pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn at(bytes: &'a [u8], pos: usize) -> Self {
        Self { bytes, pos }
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(n).ok_or(Error::Bad("truncated"))?;
        let s = self.bytes.get(self.pos..end).ok_or(Error::Bad("truncated"))?;
        self.pos = end;
        Ok(s)
    }

    pub fn skip(&mut self, n: usize) -> Result<(), Error> {
        self.take(n).map(|_| ())
    }

    pub fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    pub fn u16le(&mut self) -> Result<u16, Error> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub fn u32le(&mut self) -> Result<u32, Error> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn i32le(&mut self) -> Result<i32, Error> {
        self.u32le().map(|v| v as i32)
    }

    pub fn u16be(&mut self) -> Result<u16, Error> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    pub fn u32be(&mut self) -> Result<u32, Error> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn u64be(&mut self) -> Result<u64, Error> {
        let b = self.take(8)?;
        Ok(u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }
}

/// `0xAARRGGBB` from its channels.
pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

/// A `bits`-bit channel value scaled to 0..255 by repeating its bits
/// (5-bit `abcde` becomes `abcdeabc`), as WIC and browsers scale them;
/// a wider value keeps its top 8 bits.
pub fn scale_to_8(v: u32, bits: u32) -> u8 {
    match bits {
        0 => 0,
        8..=32 => (v >> (bits - 8)) as u8,
        1..=7 => {
            // The value at the top of a word, copied down beside itself,
            // doubling the copied length until it fills a byte. Load-
            // bearing form: a loop stepping by `bits` instead, inlined
            // into `bmp`'s pixel loop, is compiled (rustc 1.100, opt-level
            // 1) with its trip count's division hoisted to where `bits`
            // can be 0, and the process dies of a division by zero;
            // `bmp`'s `sixteen_bit_565_bitmaps_decode` runs that case,
            // which rustc 1.99.1 on Linux compiles correctly either way.
            let mut out = v << (32 - bits);
            let mut filled = bits;
            while filled < 8 {
                out |= out >> filled;
                filled *= 2;
            }
            (out >> 24) as u8
        }
        _ => 255,
    }
}

/// Applies an EXIF orientation (1 to 8; anything else is 1): the pixels
/// as a viewer that honours the tag shows them.
pub fn orient(img: Pixels, orientation: u32) -> Result<Pixels, Error> {
    let (w, h) = (img.width as usize, img.height as usize);
    if !(2..=8).contains(&orientation) {
        return Ok(img);
    }
    let swap = orientation >= 5;
    let (ow, oh) = if swap { (h, w) } else { (w, h) };
    let src = &img.pixels;
    let mut out = alloc(ow as u32, oh as u32)?;
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            out[y * ow + x] = src[sy * w + sx];
        }
    }
    Ok(Pixels { width: ow as u32, height: oh as u32, pixels: out })
}

/// `c` drawn over white: what a format without alpha keeps of a
/// translucent pixel.
pub fn over_white(c: u32) -> u32 {
    let a = c >> 24;
    if a == 255 {
        return c;
    }
    let mix = |v: u32| (v * a + 255 * (255 - a) + 127) / 255;
    0xFF00_0000 | (mix((c >> 16) & 0xFF) << 16) | (mix((c >> 8) & 0xFF) << 8) | mix(c & 0xFF)
}

/// The image drawn over white, every pixel opaque.
pub fn flatten(img: &Pixels) -> Pixels {
    Pixels { width: img.width, height: img.height, pixels: img.pixels.iter().map(|&c| over_white(c)).collect() }
}

/// A linear-light value (1.0 is white) as an sRGB byte, clipped to 0..1.
pub fn linear_to_srgb8(v: f32) -> u8 {
    let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

/// A 0..1 value as a byte, clipped.
pub fn unit_to_8(v: f32) -> u8 {
    let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    (v * 255.0 + 0.5) as u8
}

/// An image with each side at most `max`, the aspect ratio kept: each
/// output pixel the average of the input pixels it covers, weighted by
/// coverage and by alpha, so transparent pixels lend no colour.
pub fn shrink_to_fit(img: &Pixels, max: u32) -> Pixels {
    let (w, h) = (img.width, img.height);
    if w <= max && h <= max {
        return img.clone();
    }
    let (ow, oh) = if w >= h {
        (max, ((u64::from(h) * u64::from(max) + u64::from(w) / 2) / u64::from(w)).max(1) as u32)
    } else {
        (((u64::from(w) * u64::from(max) + u64::from(h) / 2) / u64::from(h)).max(1) as u32, max)
    };
    // Each output column covers input columns [x * w / ow, (x + 1) * w / ow)
    // in exact fractions; `spans` lists the covered input indices with
    // their weights in units of 1 / ow (or 1 / oh) of an input pixel.
    let spans = |n: u32, on: u32| -> Vec<Vec<(usize, u64)>> {
        (0..on)
            .map(|o| {
                let (a, b) = (u64::from(o) * u64::from(n), u64::from(o + 1) * u64::from(n));
                let mut v = Vec::new();
                let mut i = a / u64::from(on);
                while i * u64::from(on) < b {
                    let lo = (i * u64::from(on)).max(a);
                    let hi = ((i + 1) * u64::from(on)).min(b);
                    v.push((i as usize, hi - lo));
                    i += 1;
                }
                v
            })
            .collect()
    };
    let (xs, ys) = (spans(w, ow), spans(h, oh));
    let mut out = Vec::with_capacity(ow as usize * oh as usize);
    for yspan in &ys {
        for xspan in &xs {
            let (mut sa, mut sr, mut sg, mut sb, mut total) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for &(y, wy) in yspan {
                for &(x, wx) in xspan {
                    let c = img.pixels[y * w as usize + x];
                    let k = wx * wy;
                    let a = u64::from(c >> 24);
                    total += k;
                    sa += a * k;
                    sr += u64::from((c >> 16) & 0xFF) * a * k;
                    sg += u64::from((c >> 8) & 0xFF) * a * k;
                    sb += u64::from(c & 0xFF) * a * k;
                }
            }
            if sa == 0 {
                out.push(0);
                continue;
            }
            let ch = |s: u64| ((s + sa / 2) / sa).min(255) as u32;
            let a = ((sa + total / 2) / total).min(255) as u32;
            out.push((a << 24) | (ch(sr) << 16) | (ch(sg) << 8) | ch(sb));
        }
    }
    Pixels { width: ow, height: oh, pixels: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orientations_match_their_definitions() {
        // 3 x 2, each pixel its own value.
        let img = Pixels { width: 3, height: 2, pixels: vec![1, 2, 3, 4, 5, 6] };
        let o = |n| {
            let p = orient(img.clone(), n).unwrap();
            (p.width, p.height, p.pixels)
        };
        assert_eq!(o(1), (3, 2, vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(o(2), (3, 2, vec![3, 2, 1, 6, 5, 4]));
        assert_eq!(o(3), (3, 2, vec![6, 5, 4, 3, 2, 1]));
        assert_eq!(o(4), (3, 2, vec![4, 5, 6, 1, 2, 3]));
        assert_eq!(o(5), (2, 3, vec![1, 4, 2, 5, 3, 6]));
        // 6: the stored picture is turned a quarter clockwise to show it.
        assert_eq!(o(6), (2, 3, vec![4, 1, 5, 2, 6, 3]));
        assert_eq!(o(7), (2, 3, vec![6, 3, 5, 2, 4, 1]));
        assert_eq!(o(8), (2, 3, vec![3, 6, 2, 5, 1, 4]));
    }

    #[test]
    fn over_white_blends() {
        assert_eq!(over_white(0xFF12_3456), 0xFF12_3456);
        assert_eq!(over_white(0x0000_0000), 0xFFFF_FFFF);
        assert_eq!(over_white(0x8000_0000), 0xFF7F_7F7F);
    }

    #[test]
    fn shrink_averages_by_coverage_and_alpha() {
        // 4 x 2 to fit 2: halves, each 2 x 2 block averaged.
        let img = Pixels {
            width: 4,
            height: 2,
            pixels: vec![0xFFFF_0000, 0xFF00_00FF, 0, 0xFF00_FF00, 0xFFFF_0000, 0xFF00_00FF, 0, 0xFF00_FF00],
        };
        let s = shrink_to_fit(&img, 2);
        assert_eq!((s.width, s.height), (2, 1));
        assert_eq!(s.pixels, vec![0xFF80_0080, 0x8000_FF00]);
        assert_eq!(shrink_to_fit(&img, 4), img);
    }

    #[test]
    fn srgb_transfer_end_points() {
        assert_eq!(linear_to_srgb8(0.0), 0);
        assert_eq!(linear_to_srgb8(1.0), 255);
        assert_eq!(linear_to_srgb8(4.0), 255);
        assert_eq!(linear_to_srgb8(0.5), 188);
        assert_eq!(scale_to_8(31, 5), 255);
        assert_eq!(scale_to_8(16, 5), 132);
        assert_eq!(scale_to_8(1, 1), 255);
        // Repeated bits, not rounding (which gives 25).
        assert_eq!(scale_to_8(3, 5), 24);
        assert_eq!(scale_to_8(2, 2), 0xAA);
        assert_eq!(scale_to_8(0x3FF, 10), 255);
    }
}
