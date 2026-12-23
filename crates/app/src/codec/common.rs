//! The formats the common crates read: PNG, JPEG, GIF, TIFF and WebP.
//!
//! The files are untrusted: each reader takes the header's size to
//! `util::alloc`, which caps it, before the crate decodes any pixel.

use std::io::Cursor;
use std::num::NonZeroU64;

use paint_core::editor::Pixels;
use tiff::decoder::{ChunkType, Limits};
use tiff::tags::Tag;
use tiff::{ColorType as TiffColor, TiffError};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use super::{Error, exif, util};

// The pixels are copied as BGRA bytes into `u32`s read as 0xAARRGGBB.
const _: () = assert!(cfg!(target_endian = "little"));

/// The memory the PNG crate may take for its own row and chunk buffers.
const PNG_LIMIT: usize = 64 << 20;

/// The memory the GIF and WebP crates may take for metadata blocks, and the
/// TIFF crate for one tag's list of values (strip offsets and the like).
const METADATA_LIMIT: usize = 64 << 20;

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
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        gif(bytes)
    } else if [b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"].iter().any(|&magic| bytes.starts_with(magic)) {
        tiff(bytes)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        webp(bytes)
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

/// The first frame, on the logical screen: transparent where the frame does
/// not cover it, as browsers show it. The screen grows to hold a frame that
/// overhangs it.
fn gif(bytes: &[u8]) -> Result<Pixels, Error> {
    let failed = |e| match e {
        gif::DecodingError::MemoryLimit | gif::DecodingError::OutOfMemory => Error::TooLarge,
        _ => Error::Bad("GIF"),
    };
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.set_memory_limit(gif::MemoryLimit::Bytes(NonZeroU64::MIN.saturating_add(METADATA_LIMIT as u64)));
    let mut decoder = options.read_info(bytes).map_err(failed)?;
    let (screen_width, screen_height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    let frame = decoder.next_frame_info().map_err(failed)?.ok_or(Error::Bad("GIF without a picture"))?;
    let (left, top) = (u32::from(frame.left), u32::from(frame.top));
    let (frame_width, frame_height) = (u32::from(frame.width), u32::from(frame.height));
    let (width, height) = (screen_width.max(left + frame_width), screen_height.max(top + frame_height));
    let mut pixels = util::alloc(width, height)?;
    let mut own = util::alloc(frame_width, frame_height)?;
    let out = as_bytes_mut(&mut own);
    decoder.read_into_buffer(out).map_err(failed)?;
    widen(out, 4);
    for (y, row) in own.chunks_exact(frame_width as usize).enumerate() {
        let at = (top as usize + y) * width as usize + left as usize;
        pixels[at..at + row.len()].copy_from_slice(row);
    }
    Ok(Pixels { width, height, pixels })
}

/// Lossy and lossless, with or without alpha; of an animation, the first
/// frame.
fn webp(bytes: &[u8]) -> Result<Pixels, Error> {
    let failed = |e| match e {
        image_webp::DecodingError::MemoryLimitExceeded | image_webp::DecodingError::ImageTooLarge => Error::TooLarge,
        _ => Error::Bad("WebP"),
    };
    // The crate's lenient readers can fill in what a cut-short file lacks.
    let length = bytes.get(4..8).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
    if length.is_none_or(|n| u64::from(n) + 8 > bytes.len() as u64) {
        return Err(Error::Bad("WebP cut short"));
    }
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(failed)?;
    decoder.set_memory_limit(METADATA_LIMIT);
    let (width, height) = decoder.dimensions();
    let mut pixels = util::alloc(width, height)?;
    let samples = if decoder.has_alpha() { 4 } else { 3 };
    let out = as_bytes_mut(&mut pixels);
    let size = out.len() / 4 * samples;
    decoder.read_image(&mut out[..size]).map_err(failed)?;
    widen(out, samples);
    // The picture is complete: damaged metadata is no reason to refuse it.
    let turn = decoder.exif_metadata().ok().flatten().and_then(|block| exif::orientation(&block));
    util::orient(Pixels { width, height, pixels }, turn.unwrap_or(1))
}

fn tiff_unsupported() -> Error {
    Error::Message("paintSimple cannot open this kind of TIFF picture.".to_string())
}

fn tiff_error(e: TiffError) -> Error {
    match e {
        TiffError::UnsupportedError(_) => tiff_unsupported(),
        TiffError::LimitsExceeded => Error::TooLarge,
        _ => Error::Bad("TIFF"),
    }
}

type TiffDecoder<'a> = tiff::decoder::Decoder<Cursor<&'a [u8]>>;

fn tiff_open(bytes: &[u8]) -> Result<TiffDecoder<'_>, Error> {
    let mut limits = Limits::default();
    limits.decoding_buffer_size = METADATA_LIMIT;
    // A compressed strip is no longer than the file.
    limits.intermediate_buffer_size = bytes.len();
    Ok(TiffDecoder::new(Cursor::new(bytes)).map_err(tiff_error)?.with_limits(limits))
}

/// A tag's numbers; none when it is absent.
fn tiff_values(decoder: &mut TiffDecoder, tag: Tag) -> Result<Vec<u64>, Error> {
    Ok(decoder.find_tag_unsigned_vec::<u64>(tag).map_err(tiff_error)?.unwrap_or_default())
}

/// A copy of the file whose first directory calls a palette picture grey,
/// which the crate decodes: its samples are then the palette's indices.
fn as_grey(bytes: &[u8], directory: u64) -> Result<Vec<u8>, Error> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(bytes.len()).map_err(|_| Error::TooLarge)?;
    copy.extend_from_slice(bytes);
    let big_endian = bytes.starts_with(b"MM");
    let big_tiff = bytes.get(2..4).is_some_and(|v| v.contains(&43));
    let number = |at: usize, n: usize| -> Option<u64> {
        let digits = bytes.get(at..at.checked_add(n)?)?;
        let add = |v: u64, &b: &u8| v << 8 | u64::from(b);
        Some(if big_endian { digits.iter().fold(0, add) } else { digits.iter().rev().fold(0, add) })
    };
    let short = |v: u16| if big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
    // The sizes of the entry count, of an entry and of its value field.
    let (count_size, entry_size, value_size) = if big_tiff { (8, 20, 8) } else { (2, 12, 4) };
    let directory = usize::try_from(directory).map_err(|_| Error::Bad("TIFF"))?;
    let count = number(directory, count_size).ok_or(Error::Bad("TIFF"))?;
    for i in 0..usize::try_from(count).map_err(|_| Error::Bad("TIFF"))? {
        let at = directory + count_size + i * entry_size;
        if number(at, 2).ok_or(Error::Bad("TIFF"))? == 262 {
            let entry = copy.get_mut(at..at + entry_size).ok_or(Error::Bad("TIFF"))?;
            entry[2..4].copy_from_slice(&short(3));
            let value = &mut entry[entry_size - value_size..];
            value.fill(0);
            value[..2].copy_from_slice(&short(1));
        }
    }
    Ok(copy)
}

/// The first page: grey, palette, RGB and CMYK, with or without alpha.
fn tiff(bytes: &[u8]) -> Result<Pixels, Error> {
    let mut decoder = tiff_open(bytes)?;
    if tiff_values(&mut decoder, Tag::PhotometricInterpretation)? != [3] {
        return tiff_page(decoder, bytes.len(), None);
    }
    let map = tiff_values(&mut decoder, Tag::ColorMap)?;
    let directory = decoder.ifd_pointer().ok_or(Error::Bad("TIFF"))?.0;
    let grey = as_grey(bytes, directory)?;
    tiff_page(tiff_open(&grey)?, grey.len(), Some(&map))
}

/// The pixels of the page `decoder` is at; with a colour map, its grey
/// samples are indices into it.
fn tiff_page(mut decoder: TiffDecoder, length: usize, map: Option<&[u64]>) -> Result<Pixels, Error> {
    let (width, height) = decoder.dimensions().map_err(tiff_error)?;
    let mut pixels = util::alloc(width, height)?;
    let color = decoder.colortype().map_err(tiff_error)?;
    let (samples, bits) = (usize::from(color.num_samples()), u32::from(color.bit_depth()));
    let extra = tiff_values(&mut decoder, Tag::ExtraSamples)?;
    // Unsigned integers only; FillOrder 2 would mirror the bits of a byte,
    // and the crate ignores it.
    let decodable = samples <= 5
        && tiff_values(&mut decoder, Tag::SamplesPerPixel)?.first().is_none_or(|&n| n <= 5)
        && tiff_values(&mut decoder, Tag::SampleFormat)?.iter().all(|&f| f == 1)
        && tiff_values(&mut decoder, Tag::FillOrder)?.iter().all(|&f| f == 1)
        && match color {
            TiffColor::Gray(_) => matches!(bits, 1 | 2 | 4 | 8) || (bits == 16 && map.is_none()),
            _ => matches!(bits, 8 | 16) && map.is_none(),
        };
    if !decodable {
        return Err(tiff_unsupported());
    }
    if map.is_some_and(|m| m.len() != 3 << bits) {
        return Err(Error::Bad("TIFF colour map"));
    }
    let tiled = decoder.get_chunk_type() == ChunkType::Tile;
    if tiled && decoder.chunk_dimensions().0 > 1 << 16 {
        return Err(tiff_unsupported());
    }
    // Planar pictures hold one sample's plane after another. In tiles, the
    // crate panics on them (0.11.3 takes a later plane's tile padding wrong).
    let planar = samples > 1 && tiff_values(&mut decoder, Tag::PlanarConfiguration)? == [2];
    if planar && tiled {
        return Err(tiff_unsupported());
    }
    // Checked here: lenient JPEG decoding would fill in a missing part.
    let (offsets, counts) =
        if tiled { (Tag::TileOffsets, Tag::TileByteCounts) } else { (Tag::StripOffsets, Tag::StripByteCounts) };
    let (offsets, counts) = (tiff_values(&mut decoder, offsets)?, tiff_values(&mut decoder, counts)?);
    if offsets.iter().zip(&counts).any(|(&at, &n)| at.checked_add(n).is_none_or(|end| end > length as u64)) {
        return Err(Error::Bad("TIFF cut short"));
    }
    let (planes, per_pixel) = if planar { (samples, 1) } else { (1, samples) };
    let (w, h) = (width as usize, height as usize);
    let row = (w * per_pixel * bits as usize).div_ceil(8);
    let size = decoder.image_buffer_layout().map_err(tiff_error)?.complete_len;
    if size != row * h * planes {
        return Err(tiff_unsupported());
    }
    let mut data = Vec::new();
    data.try_reserve_exact(size).map_err(|_| Error::TooLarge)?;
    data.resize(size, 0u8);
    decoder.read_image_bytes(&mut data).map_err(tiff_error)?;

    // Sample `s` of the pixel at (x, y), as stored.
    let sample = |x: usize, y: usize, s: usize| -> u32 {
        let (start, i) = if planar { ((s * h + y) * row, x) } else { (y * row, x * samples + s) };
        match bits {
            16 => u32::from(u16::from_le_bytes([data[start + 2 * i], data[start + 2 * i + 1]])),
            8 => u32::from(data[start + i]),
            _ => {
                let bit = i * bits as usize;
                u32::from(data[start + bit / 8]) >> (8 - bits as usize - bit % 8) & ((1 << bits) - 1)
            }
        }
    };
    let value = |x, y, s| util::scale_to_8(sample(x, y, s), bits);
    // Old writers put 8-bit values in the 16-bit colour map.
    let map_shift = if map.is_some_and(|m| m.iter().all(|&v| v < 256)) { 0 } else { 8 };
    // Where the alpha sample is, when the first extra sample is one.
    let colours = match color {
        TiffColor::RGB(_) | TiffColor::RGBA(_) | TiffColor::YCbCr(_) => 3,
        TiffColor::CMYK(_) | TiffColor::CMYKA(_) => 4,
        _ => 1,
    };
    let has_alpha = samples > colours && (matches!(extra.first(), Some(1 | 2)) || extra.is_empty());
    let associated = extra.first() == Some(&1);
    for (y, out) in pixels.chunks_exact_mut(w).enumerate() {
        for (x, out) in out.iter_mut().enumerate() {
            let (mut r, mut g, mut b) = match color {
                TiffColor::RGB(_) | TiffColor::RGBA(_) => (value(x, y, 0), value(x, y, 1), value(x, y, 2)),
                TiffColor::CMYK(_) | TiffColor::CMYKA(_) => {
                    let white = 255 - u32::from(value(x, y, 3));
                    let ink = |s| ((255 - u32::from(value(x, y, s))) * white / 255) as u8;
                    (ink(0), ink(1), ink(2))
                }
                TiffColor::YCbCr(_) => {
                    let luma = f32::from(value(x, y, 0));
                    let (cb, cr) = (f32::from(value(x, y, 1)) - 128.0, f32::from(value(x, y, 2)) - 128.0);
                    let byte = |v: f32| (v + 0.5).clamp(0.0, 255.0) as u8;
                    (byte(luma + 1.402 * cr), byte(luma - 0.344_136 * cb - 0.714_136 * cr), byte(luma + 1.772 * cb))
                }
                _ => match map {
                    Some(map) => {
                        let i = sample(x, y, 0) as usize;
                        let entry = |plane: usize| (map[(plane << bits) + i] >> map_shift) as u8;
                        (entry(0), entry(1), entry(2))
                    }
                    None => {
                        let grey = value(x, y, 0);
                        (grey, grey, grey)
                    }
                },
            };
            let a = if has_alpha { value(x, y, colours) } else { 255 };
            if associated && a != 0 {
                let undo = |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
                (r, g, b) = (undo(r), undo(g), undo(b));
            }
            *out = util::argb(a, r, g, b);
        }
    }
    let turn = tiff_values(&mut decoder, Tag::Orientation)?.first().map_or(1, |&v| v as u32);
    util::orient(Pixels { width, height, pixels }, turn)
}
