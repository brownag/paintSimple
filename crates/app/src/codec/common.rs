//! The formats the common crates read: PNG and JPEG. GIF, TIFF and WebP
//! are not wired in yet.
//!
//! The files are untrusted: each reader takes the header's size to
//! `util::alloc`, which caps it, before the crate decodes any pixel.

use std::io::Cursor;

use paint_core::editor::Pixels;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use super::{Error, exif, util};

// The pixels are copied as BGRA bytes into `u32`s read as 0xAARRGGBB.
const _: () = assert!(cfg!(target_endian = "little"));

/// The memory the PNG crate may take for its own row and chunk buffers.
const PNG_LIMIT: usize = 64 << 20;

/// The pixels' memory as bytes.
pub fn as_bytes(p: &[u32]) -> &[u8] {
    // SAFETY: u8's alignment is 1 and every byte of a u32 is initialised,
    // so the u32s' memory may be viewed as bytes; the length covers exactly
    // that memory.
    unsafe { std::slice::from_raw_parts(p.as_ptr().cast::<u8>(), std::mem::size_of_val(p)) }
}

/// The pixels' memory as bytes to write.
fn as_bytes_mut(p: &mut [u32]) -> &mut [u8] {
    // SAFETY: u8's alignment is 1 and every byte pattern is a valid u32,
    // so the u32s' memory may be viewed and written as bytes; the length
    // covers exactly that memory.
    unsafe { std::slice::from_raw_parts_mut(p.as_mut_ptr().cast::<u8>(), std::mem::size_of_val(p)) }
}

/// Decodes a picture in one of the common formats, told by its signature,
/// the EXIF orientation applied.
pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(bytes)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        jpeg(bytes)
    } else {
        Err(Error::NoDecoder)
    }
}

/// Turns the samples at the front of `bytes` (2: grey and alpha, 3: RGB,
/// 4: RGBA) into BGRA over the whole of it. Back to front, so that no
/// sample is overwritten before it is read.
fn widen(bytes: &mut [u8], samples: usize) {
    for i in (0..bytes.len() / 4).rev() {
        let at = i * samples;
        let bgra = match samples {
            2 => [bytes[at], bytes[at], bytes[at], bytes[at + 1]],
            3 => [bytes[at + 2], bytes[at + 1], bytes[at], 255],
            _ => [bytes[at + 2], bytes[at + 1], bytes[at], bytes[at + 3]],
        };
        bytes[i * 4..i * 4 + 4].copy_from_slice(&bgra);
    }
}

fn png_error(e: png::DecodingError) -> Error {
    match e {
        png::DecodingError::LimitsExceeded => Error::TooLarge,
        _ => Error::Bad("PNG"),
    }
}

/// Every colour type and depth; of an animation, the default image.
fn png(bytes: &[u8]) -> Result<Pixels, Error> {
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: PNG_LIMIT });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let header = decoder.read_header_info().map_err(png_error)?;
    let (width, height) = (header.width, header.height);
    let mut pixels = util::alloc(width, height)?;
    let mut reader = decoder.read_info().map_err(png_error)?;
    let samples = reader.output_color_type().0.samples();
    let out = as_bytes_mut(&mut pixels);
    reader.next_frame(out).map_err(png_error)?;
    widen(out, samples);
    // An eXIf chunk may follow the pixels. They are complete by now, so
    // damage after them is no reason to refuse the file.
    let _ = reader.finish();
    let turn = reader.info().exif_metadata.as_deref().and_then(exif::orientation);
    util::orient(Pixels { width, height, pixels }, turn.unwrap_or(1))
}

/// Grey, YCbCr, CMYK and YCCK, baseline and progressive.
fn jpeg(bytes: &[u8]) -> Result<Pixels, Error> {
    // Strict first: otherwise a file cut short decodes, the missing part
    // filled in. A file that has its end is then tried again without, so
    // that a complete but slightly malformed photograph still opens.
    jpeg_as(bytes, true).or_else(|e| if ends_after_last_scan(bytes) { jpeg_as(bytes, false) } else { Err(e) })
}

/// Whether the end-of-image marker follows the last start of a scan: the
/// file was not cut short. (The last, because an EXIF thumbnail is a whole
/// JPEG near the start; in a scan's data, 0xFF never precedes either
/// marker's code.)
fn ends_after_last_scan(bytes: &[u8]) -> bool {
    let last = |code| bytes.windows(2).rposition(|w| w == [0xFF, code]);
    matches!((last(0xDA), last(0xD9)), (Some(scan), Some(end)) if end > scan)
}

fn jpeg_as(bytes: &[u8], strict: bool) -> Result<Pixels, Error> {
    let bad = |_| Error::Bad("JPEG");
    // The crate's default largest side, 16384, is below what the format
    // and `util::alloc` allow. RGB output: its CMYK and YCCK conversions
    // write three bytes a pixel.
    let options = DecoderOptions::default()
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX))
        .set_strict_mode(strict)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().map_err(bad)?;
    let info = decoder.info().ok_or(Error::Bad("JPEG"))?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    let mut pixels = util::alloc(width, height)?;
    let out = as_bytes_mut(&mut pixels);
    decoder.decode_into(out).map_err(bad)?;
    widen(out, 3);
    let turn = decoder.exif().and_then(|block| exif::orientation(block));
    util::orient(Pixels { width, height, pixels }, turn.unwrap_or(1))
}
