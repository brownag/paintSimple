//! PNG, JPEG, GIF and TIFF, and the pixel layouts each is written from.

use std::io::Cursor;

use jpeg_encoder::{ColorType, Encoder, PixelDensity, SamplingFactor};
use paint_core::editor::Pixels;
use paint_core::quantize;
use tiff::encoder::{Compression, Rational, TiffEncoder, colortype};
use tiff::tags::{ResolutionUnit, Tag};

use super::{Error, util};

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

fn rgb(img: &Pixels) -> Vec<u8> {
    img.pixels.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect()
}

/// A lossless PNG in the narrowest layout that holds the picture: a
/// palette (1 to 8 bits, its alpha in tRNS) when the picture has at most
/// 256 colours, else 24 bits, or 32 with alpha when any pixel is
/// translucent.
pub fn png(img: &Pixels) -> Result<Vec<u8>, Error> {
    let failed = |_| Error::Bad("PNG encoder");
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, img.width, img.height);
    // 96 dpi, in pixels per metre.
    encoder.set_pixel_dims(Some(png::PixelDimensions { xppu: 3780, yppu: 3780, unit: png::Unit::Meter }));
    let data = if let Some(q) = quantize::exact(&img.pixels, 256) {
        let (bits, depth) = match q.palette.len() {
            0..=2 => (1, png::BitDepth::One),
            3..=4 => (2, png::BitDepth::Two),
            5..=16 => (4, png::BitDepth::Four),
            _ => (8, png::BitDepth::Eight),
        };
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(depth);
        encoder.set_palette(
            q.palette.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect::<Vec<_>>(),
        );
        if q.palette.iter().any(|&c| c >> 24 != 255) {
            encoder.set_trns(q.palette.iter().map(|&c| (c >> 24) as u8).collect::<Vec<_>>());
        }
        pack(&q.indices, img.width, bits).1
    } else if translucent(img) {
        encoder.set_color(png::ColorType::Rgba);
        img.pixels.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]).collect()
    } else {
        encoder.set_color(png::ColorType::Rgb);
        rgb(img)
    };
    let mut writer = encoder.write_header().map_err(failed)?;
    writer.write_image_data(&data).map_err(failed)?;
    writer.finish().map_err(failed)?;
    Ok(out)
}

/// A JPEG of the picture drawn over white, its colour at full resolution.
pub fn jpeg(img: &Pixels) -> Result<Vec<u8>, Error> {
    let (Ok(width), Ok(height)) = (u16::try_from(img.width), u16::try_from(img.height)) else {
        return Err(Error::Message("A JPEG picture can be at most 65535 pixels wide or high.".to_string()));
    };
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, (JPEG_QUALITY * 100.0).round() as u8);
    encoder.set_sampling_factor(SamplingFactor::F_1_1);
    encoder.set_density(PixelDensity::dpi(96));
    encoder.encode(&rgb(&util::flatten(img)), width, height, ColorType::Rgb).map_err(|_| Error::Bad("JPEG encoder"))?;
    Ok(out)
}

/// A GIF: pixels under half alpha become the transparent index, the rest
/// are drawn over white and quantised to the palette's other entries.
pub fn gif(img: &Pixels) -> Result<Vec<u8>, Error> {
    let failed = |_| Error::Bad("GIF encoder");
    let (Ok(width), Ok(height)) = (u16::try_from(img.width), u16::try_from(img.height)) else {
        return Err(Error::Message("A GIF picture can be at most 65535 pixels wide or high.".to_string()));
    };
    let clear = |c: u32| c >> 24 < 128;
    let opaque: Vec<u32> = img.pixels.iter().filter(|&&c| !clear(c)).map(|&c| util::over_white(c)).collect();
    let has_clear = opaque.len() < img.pixels.len();
    let q = if opaque.is_empty() {
        quantize::Quantized { palette: Vec::new(), indices: Vec::new() }
    } else {
        quantize::quantize(&opaque, if has_clear { 255 } else { 256 })
    };
    let mut palette = q.palette;
    let clear_index = palette.len() as u8;
    if has_clear {
        palette.push(0);
    }
    let mut next = q.indices.iter();
    let indices: Vec<u8> =
        img.pixels.iter().map(|&c| if clear(c) { clear_index } else { *next.next().unwrap_or(&0) }).collect();
    let table: Vec<u8> = palette.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect();
    let mut out = Vec::new();
    let mut encoder = gif::Encoder::new(&mut out, width, height, &table).map_err(failed)?;
    let frame = gif::Frame {
        width,
        height,
        buffer: indices.into(),
        transparent: has_clear.then_some(clear_index),
        ..gif::Frame::default()
    };
    encoder.write_frame(&frame).map_err(failed)?;
    encoder.into_inner().map_err(|_| Error::Bad("GIF encoder"))?;
    Ok(out)
}

/// An LZW-compressed TIFF: 24 bits, or 32 with (unassociated) alpha when
/// any pixel is translucent.
pub fn tiff(img: &Pixels) -> Result<Vec<u8>, Error> {
    let failed = |_| Error::Bad("TIFF encoder");
    let mut out = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut out).map_err(failed)?.with_compression(Compression::Lzw);
    let dpi = Rational { n: 96, d: 1 };
    if translucent(img) {
        let data: Vec<u8> =
            img.pixels.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]).collect();
        let mut image = encoder.new_image::<colortype::RGBA8>(img.width, img.height).map_err(failed)?;
        // The crate's `extra_samples` would add a fifth sample; this only
        // says what the fourth is (2: unassociated alpha).
        image.encoder().write_tag(Tag::ExtraSamples, &[2u16][..]).map_err(failed)?;
        image.resolution(ResolutionUnit::Inch, dpi);
        image.write_data(&data).map_err(failed)?;
    } else {
        let mut image = encoder.new_image::<colortype::RGB8>(img.width, img.height).map_err(failed)?;
        image.resolution(ResolutionUnit::Inch, dpi);
        image.write_data(&rgb(img)).map_err(failed)?;
    }
    Ok(out.into_inner())
}
