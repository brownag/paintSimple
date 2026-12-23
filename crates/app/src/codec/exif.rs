//! The one EXIF tag the readers need: the orientation.

use super::util::Reader;

/// Tag 274 from the first image directory of a TIFF-structured block (a
/// JPEG's or a PNG's EXIF data, with or without the `Exif\0\0` prefix):
/// `None` when the block has no such tag or is damaged.
pub fn orientation(block: &[u8]) -> Option<u32> {
    let tiff = block.strip_prefix(b"Exif\0\0").unwrap_or(block);
    let big = match tiff.get(..2)? {
        b"II" => false,
        b"MM" => true,
        _ => return None,
    };
    let u16_of = |r: &mut Reader| if big { r.u16be() } else { r.u16le() }.ok();
    let u32_of = |r: &mut Reader| if big { r.u32be() } else { r.u32le() }.ok();
    let mut r = Reader::at(tiff, 2);
    if u16_of(&mut r)? != 42 {
        return None;
    }
    r.pos = u32_of(&mut r)? as usize;
    for _ in 0..u16_of(&mut r)? {
        let (tag, kind) = (u16_of(&mut r)?, u16_of(&mut r)?);
        r.skip(4).ok()?;
        let mut value = Reader::new(r.take(4).ok()?);
        if tag == 274 {
            // A SHORT sits in the value field's first two bytes.
            return match kind {
                3 => u16_of(&mut value).map(u32::from),
                4 => u32_of(&mut value),
                _ => None,
            };
        }
    }
    None
}
