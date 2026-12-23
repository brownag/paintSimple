//! PNG, JPEG, GIF and TIFF. No encoder is wired in yet, so each returns
//! an error; the pixel layouts they will write from are here.

use paint_core::editor::Pixels;

use super::Error;

/// JPEG quality, 0 to 1: a browser's default for `canvas.toBlob`, and so
/// jspaint's.
pub const JPEG_QUALITY: f32 = 0.92;

fn translucent(img: &Pixels) -> bool {
    img.pixels.iter().any(|&p| p >> 24 != 255)
}

/// Indices packed `bits` bits each, 8 / `bits` to a byte, high bits
/// first, rows `stride` bytes.
fn pack(indices: &[u8], w: u32, bits: u32) -> (u32, Vec<u8>) {
    let stride = (w * bits).div_ceil(8);
    let per_byte = (8 / bits) as usize;
    let mut out = Vec::with_capacity(stride as usize * indices.len() / w as usize);
    for row in indices.chunks_exact(w as usize) {
        for chunk in row.chunks(per_byte) {
            let mut byte = 0u8;
            for (j, &i) in chunk.iter().enumerate() {
                byte |= i << (8 - bits as usize * (j + 1));
            }
            out.push(byte);
        }
    }
    (stride, out)
}

fn bgr(img: &Pixels) -> Vec<u8> {
    img.pixels.iter().flat_map(|&c| [c as u8, (c >> 8) as u8, (c >> 16) as u8]).collect()
}

/// A lossless PNG.
pub fn png(_img: &Pixels) -> Result<Vec<u8>, Error> {
    Err(Error::Bad("no encoder yet"))
}

/// A JPEG of the picture drawn over white.
pub fn jpeg(_img: &Pixels) -> Result<Vec<u8>, Error> {
    Err(Error::Bad("no encoder yet"))
}

/// A GIF of at most 256 colours.
pub fn gif(_img: &Pixels) -> Result<Vec<u8>, Error> {
    Err(Error::Bad("no encoder yet"))
}

/// An LZW-compressed TIFF.
pub fn tiff(_img: &Pixels) -> Result<Vec<u8>, Error> {
    Err(Error::Bad("no encoder yet"))
}
