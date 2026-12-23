//! The formats the common crates will read: PNG, JPEG, GIF, TIFF and
//! WebP. Until they are wired in, nothing here reads them.

use paint_core::editor::Pixels;

use super::Error;

// The pixels are copied as BGRA bytes into `u32`s read as 0xAARRGGBB.
const _: () = assert!(cfg!(target_endian = "little"));

/// The pixels' memory as bytes.
pub fn as_bytes(p: &[u32]) -> &[u8] {
    // SAFETY: u8's alignment is 1 and every byte of a u32 is initialised,
    // so the u32s' memory may be viewed as bytes; the length covers exactly
    // that memory.
    unsafe { std::slice::from_raw_parts(p.as_ptr().cast::<u8>(), std::mem::size_of_val(p)) }
}

/// Decodes a picture in one of the common formats: none is recognised yet.
pub fn decode(_bytes: &[u8]) -> Result<Pixels, Error> {
    Err(Error::NoDecoder)
}
