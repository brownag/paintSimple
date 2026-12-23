//! Icons (ICO), cursors (CUR) and animated cursors (ANI).
//!
//! Reading opens the largest image (most pixels, then most bits per
//! pixel), measured from the image's own header rather than the
//! directory, which stores 256 as 0 and cannot say more. An entry is a
//! PNG (read through `common`) or a DIB (`bmp`). An animated cursor opens at
//! the frame its sequence shows first.
//!
//! Writing makes one entry of the picture's size; a picture larger than
//! 256 x 256, the format's limit, is shrunk to fit. An entry with a side
//! of 256 is PNG-compressed, as Windows writes them; smaller ones are
//! 32-bit DIBs with an AND mask, which every version of Windows reads.

use paint_core::editor::Pixels;

use super::util::{self, Reader};
use super::{Error, bmp, common, encode};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Whether `b` starts like an icon (type 1) or cursor (type 2) file.
pub fn sniff(b: &[u8]) -> bool {
    b.len() >= 6 && b[0] == 0 && b[1] == 0 && matches!(b[2], 1 | 2) && b[3] == 0 && (b[4] != 0 || b[5] != 0)
}

/// Whether `b` is a RIFF ACON (animated cursor) file.
pub fn sniff_ani(b: &[u8]) -> bool {
    b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"ACON"
}

struct Entry<'a> {
    data: &'a [u8],
    area: u64,
    bpp: u32,
}

/// The size and depth an entry's own header gives.
fn measure(data: &[u8]) -> Option<(u64, u32)> {
    if data.starts_with(PNG) {
        let mut r = Reader::at(data, 16);
        let (w, h) = (r.u32be().ok()?, r.u32be().ok()?);
        return Some((u64::from(w) * u64::from(h), 32));
    }
    let mut r = Reader::new(data);
    let size = r.u32le().ok()?;
    if size == 12 {
        let (w, h) = (r.u16le().ok()?, r.u16le().ok()?);
        let bpp = Reader::at(data, 10).u16le().ok()?;
        return Some((u64::from(w) * u64::from(h / 2), u32::from(bpp)));
    }
    let (w, h) = (r.i32le().ok()?, r.i32le().ok()?);
    let bpp = Reader::at(data, 14).u16le().ok()?;
    Some((u64::from(w.unsigned_abs()) * u64::from(h.unsigned_abs() / 2), u32::from(bpp)))
}

/// An ICO or CUR file's largest image.
pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not an icon"));
    }
    let mut r = Reader::at(bytes, 4);
    let count = r.u16le()?;
    let mut entries = Vec::new();
    for _ in 0..count {
        let e = r.take(16)?;
        let size = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let at = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        // Some writers give the last entry a size that runs past the end
        // of the file: take what is there.
        let Some(data) = bytes.get(at..at.saturating_add(size).min(bytes.len())) else { continue };
        if let Some((area, bpp)) = measure(data) {
            entries.push(Entry { data, area, bpp });
        }
    }
    entries.sort_by(|a, b| b.area.cmp(&a.area).then(b.bpp.cmp(&a.bpp)));
    let mut last = Error::Bad("no icon entries");
    for e in entries {
        let got = if e.data.starts_with(PNG) {
            common::decode(e.data)
        } else {
            bmp::decode_dib(e.data, None, bmp::Mode::Icon)
        };
        match got {
            Ok(p) => return Ok(p),
            Err(err) => last = err,
        }
    }
    Err(last)
}

/// An animated cursor's first frame shown: the sequence's first, else the
/// first stored.
pub fn decode_ani(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff_ani(bytes) {
        return Err(Error::Bad("not an animated cursor"));
    }
    let mut frames: Vec<&[u8]> = Vec::new();
    let mut first = 0usize;
    // The header's AF_ICON flag: frames are ICO or CUR files, else bare DIBs.
    let mut icon_frames = true;
    let mut r = Reader::at(bytes, 12);
    while r.remaining() >= 8 {
        let id: [u8; 4] = r.take(4)?.try_into().unwrap_or_default();
        let len = r.u32le()? as usize;
        let body = r.take(len.min(r.remaining()))?;
        if len % 2 == 1 && r.remaining() > 0 {
            r.skip(1)?;
        }
        match &id {
            b"anih" if body.len() >= 36 => icon_frames = body[32] & 1 != 0,
            b"seq " if body.len() >= 4 => first = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize,
            b"LIST" if body.starts_with(b"fram") => {
                let mut l = Reader::at(body, 4);
                while l.remaining() >= 8 {
                    let sid = l.take(4)?;
                    let slen = l.u32le()? as usize;
                    let sbody = l.take(slen.min(l.remaining()))?;
                    if slen % 2 == 1 && l.remaining() > 0 {
                        l.skip(1)?;
                    }
                    if sid == b"icon" {
                        frames.push(sbody);
                    }
                }
            }
            _ => {}
        }
    }
    let frame = frames.get(first).or(frames.first()).ok_or(Error::Bad("no frames"))?;
    if icon_frames || sniff(frame) { decode(frame) } else { bmp::decode_dib(frame, None, bmp::Mode::Icon) }
}

/// A one-entry icon, or a cursor with its hot spot at `hotspot`.
pub fn encode(img: &Pixels, hotspot: Option<(u16, u16)>) -> Result<Vec<u8>, Error> {
    let img = util::shrink_to_fit(img, 256);
    let data = if img.width == 256 || img.height == 256 { encode::png(&img)? } else { bmp::icon_dib(&img) };
    let mut out = Vec::with_capacity(22 + data.len());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(if hotspot.is_some() { 2u16 } else { 1 }).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    // A side of 256 is stored as 0.
    out.push(img.width as u8);
    out.push(img.height as u8);
    out.extend_from_slice(&[0, 0]);
    let (a, b) = hotspot.unwrap_or((1, 32));
    out.extend_from_slice(&a.to_le_bytes());
    out.extend_from_slice(&b.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes());
    out.extend(data);
    Ok(out)
}
