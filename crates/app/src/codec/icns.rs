//! Apple icon files (ICNS): the largest image of the family. PNG entries
//! go through `common`, as do JPEG 2000 entries, which it does not read;
//! ARGB entries and 24-bit RGB entries
//! (with their 8-bit masks) through the format's own run-length coding.
//! The 1-, 4- and 8-bit entries of classic Mac OS are not read.

use paint_core::editor::Pixels;

use super::util::{self, Reader, argb};
use super::{Error, common};

pub fn sniff(b: &[u8]) -> bool {
    b.len() >= 8 && &b[..4] == b"icns"
}

/// The side of each entry type with a fixed size.
fn side(kind: &[u8]) -> Option<u32> {
    Some(match kind {
        b"is32" | b"s8mk" | b"ic04" | b"icp4" => 16,
        b"icsb" => 18,
        b"sb24" => 24,
        b"il32" | b"l8mk" | b"ic05" | b"icp5" | b"ic11" => 32,
        b"icsB" => 36,
        b"ih32" | b"h8mk" | b"SB24" => 48,
        b"icp6" | b"ic12" => 64,
        b"it32" | b"t8mk" | b"ic07" => 128,
        b"ic08" | b"ic13" => 256,
        b"ic09" | b"ic14" => 512,
        b"ic10" => 1024,
        _ => return None,
    })
}

/// `count` planes of `n` bytes in the format's run-length coding, each
/// plane coded on its own: a control byte `b` below 128 starts b + 1
/// literal bytes, one from 128 a run of b - 125 copies of the next byte.
/// A run past a plane's end is cut there.
fn unpack(src: &[u8], n: usize, count: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(n * count);
    let mut i = 0;
    for plane in 1..=count {
        let end = plane * n;
        while out.len() < end {
            let b = *src.get(i).ok_or(Error::Bad("truncated ICNS run"))?;
            i += 1;
            if b < 128 {
                let k = usize::from(b) + 1;
                out.extend_from_slice(src.get(i..i + k).ok_or(Error::Bad("truncated ICNS run"))?);
                i += k;
            } else {
                let v = *src.get(i).ok_or(Error::Bad("truncated ICNS run"))?;
                i += 1;
                out.extend(std::iter::repeat_n(v, usize::from(b) - 125));
            }
        }
        out.truncate(end);
    }
    Ok(out)
}

enum Data<'a> {
    /// PNG or JPEG 2000.
    Encoded(&'a [u8]),
    Argb(&'a [u8], u32),
    Rgb(&'a [u8], u32, Option<&'a [u8]>),
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not ICNS"));
    }
    let mut entries: Vec<(&[u8], &[u8])> = Vec::new();
    let mut r = Reader::at(bytes, 8);
    while r.remaining() >= 8 {
        let kind = r.take(4)?;
        let len = r.u32be()? as usize;
        let body = r.take(len.saturating_sub(8).min(r.remaining()))?;
        entries.push((kind, body));
    }
    let mask_for = |s: u32| -> Option<&[u8]> {
        let want: &[u8] = match s {
            16 => b"s8mk",
            32 => b"l8mk",
            48 => b"h8mk",
            128 => b"t8mk",
            _ => return None,
        };
        entries.iter().find(|(k, _)| *k == want).map(|(_, b)| *b)
    };
    let mut found: Vec<(u64, Data)> = Vec::new();
    for &(kind, body) in &entries {
        let Some(s) = side(kind) else { continue };
        if body.starts_with(b"\x89PNG") {
            let mut ihdr = Reader::at(body, 16);
            let (w, h) = (ihdr.u32be().unwrap_or(s), ihdr.u32be().unwrap_or(s));
            found.push((u64::from(w) * u64::from(h), Data::Encoded(body)));
        } else if body.starts_with(b"\0\0\0\x0CjP  ") || body.starts_with(b"\xFF\x4F\xFF\x51") {
            found.push((u64::from(s) * u64::from(s), Data::Encoded(body)));
        } else if body.starts_with(b"ARGB") {
            found.push((u64::from(s) * u64::from(s), Data::Argb(&body[4..], s)));
        } else if matches!(kind, b"is32" | b"il32" | b"ih32" | b"it32") {
            let body = if kind == b"it32" { body.get(4..).unwrap_or(&[]) } else { body };
            found.push((u64::from(s) * u64::from(s), Data::Rgb(body, s, mask_for(s))));
        }
    }
    found.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut last = Error::Bad("no readable ICNS entries");
    for (_, data) in found {
        let got = match data {
            Data::Encoded(b) => common::decode(b),
            Data::Argb(b, s) => argb_entry(b, s),
            Data::Rgb(b, s, mask) => rgb_entry(b, s, mask),
        };
        match got {
            Ok(p) => return Ok(p),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn argb_entry(b: &[u8], s: u32) -> Result<Pixels, Error> {
    let n = (s * s) as usize;
    let planes = unpack(b, n, 4)?;
    let mut img = util::blank(s, s)?;
    for (i, p) in img.pixels.iter_mut().enumerate() {
        *p = argb(planes[i], planes[n + i], planes[2 * n + i], planes[3 * n + i]);
    }
    Ok(img)
}

fn rgb_entry(b: &[u8], s: u32, mask: Option<&[u8]>) -> Result<Pixels, Error> {
    let n = (s * s) as usize;
    let mut img = util::blank(s, s)?;
    if b.len() == 4 * n {
        // Uncompressed, four bytes a pixel, the first unused.
        for (p, c) in img.pixels.iter_mut().zip(b.as_chunks::<4>().0) {
            *p = argb(255, c[1], c[2], c[3]);
        }
    } else {
        let planes = unpack(b, n, 3)?;
        for (i, p) in img.pixels.iter_mut().enumerate() {
            *p = argb(255, planes[i], planes[n + i], planes[2 * n + i]);
        }
    }
    if let Some(m) = mask.filter(|m| m.len() >= n) {
        for (p, &a) in img.pixels.iter_mut().zip(m) {
            *p = (*p & 0xFF_FFFF) | (u32::from(a) << 24);
        }
    }
    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: &[u8], body: &[u8]) -> Vec<u8> {
        let mut v = kind.to_vec();
        v.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
        v.extend_from_slice(body);
        v
    }

    fn file(entries: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = entries.concat();
        let mut v = b"icns".to_vec();
        v.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
        v.extend(body);
        v
    }

    #[test]
    fn rgb_with_mask_and_argb() {
        // is32: each plane 256 copies of one value (runs of 130 and
        // 126): R 200, G 0, B 7.
        let mut rle = Vec::new();
        for v in [200u8, 0, 7] {
            rle.extend_from_slice(&[255, v, 251, v]);
        }
        let mask = vec![128u8; 256];
        let b = file(&[entry(b"is32", &rle), entry(b"s8mk", &mask)]);
        let p = decode(&b).unwrap();
        assert_eq!((p.width, p.height), (16, 16));
        assert!(p.pixels.iter().all(|&c| c == 0x80C8_0007));
        // ic05 (32 x 32) ARGB wins as the larger.
        let mut argb_body = b"ARGB".to_vec();
        for v in [255u8, 1, 2, 3] {
            for _ in 0..8 {
                argb_body.extend_from_slice(&[255, v]);
            }
        }
        let b = file(&[entry(b"is32", &rle), entry(b"s8mk", &mask), entry(b"ic05", &argb_body)]);
        let p = decode(&b).unwrap();
        assert_eq!((p.width, p.height), (32, 32));
        assert!(p.pixels.iter().all(|&c| c == 0xFF01_0203));
        assert!(decode(&file(&[entry(b"is32", &rle[..5])])).is_err());
    }
}
