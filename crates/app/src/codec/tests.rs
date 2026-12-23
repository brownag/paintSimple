//! The public API's tests: every save format's round trip, the dispatch
//! by content and extension, the messages, and a cross-check against
//! another program's decoding.

use std::path::PathBuf;

use paint_core::editor::Pixels;

use super::*;

const SIZES: [(u32, u32); 3] = [(1, 1), (257, 3), (16, 16)];

fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> u32) -> Pixels {
    Pixels {
        width: w,
        height: h,
        pixels: (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect(),
    }
}

/// Opaque, a different colour nearly everywhere.
fn many(w: u32, h: u32) -> Pixels {
    image(w, h, |x, y| {
        0xFF00_0000 | x.wrapping_mul(0x9E37).wrapping_add(y.wrapping_mul(0x7F4A_7C15)).wrapping_mul(0x2545_F491) >> 8
    })
}

/// Opaque, `n` colours.
fn few(w: u32, h: u32, n: u32) -> Pixels {
    let colours = [0xFF00_0000, 0xFFFF_FFFF, 0xFFFF_0000, 0xFF00_80FF, 0xFF12_3456, 0xFFFE_DCBA];
    image(w, h, |x, y| colours[((x + 2 * y) % n) as usize])
}

/// Every alpha, colour under it.
fn translucent(w: u32, h: u32) -> Pixels {
    image(w, h, |x, y| ((x * 7 + y * 31) % 256) << 24 | (x * 0x0001_0307 + y * 0x0007_0503) & 0xFF_FFFF)
}

/// Three colours and transparency, none of them half-way.
fn few_with_holes(w: u32, h: u32) -> Pixels {
    image(w, h, |x, y| [0xFFFF_0000, 0x0012_3456, 0xFF00_00FF, 0xFFFF_FFFF][((x + y) % 4) as usize])
}

/// A smooth picture, as JPEG is made for: no step over 16.
fn smooth(w: u32, h: u32) -> Pixels {
    let side = w.max(h).max(16);
    image(w, h, |x, y| 0xFF00_0000 | ((x * 255 / side) << 16) | ((y * 255 / side) << 8) | 0x80)
}

fn cleared(img: &Pixels) -> Pixels {
    let mut p = img.clone();
    for c in &mut p.pixels {
        if *c >> 24 == 0 {
            *c = 0;
        }
    }
    p
}

fn distinct(img: &Pixels) -> usize {
    let mut v = img.pixels.clone();
    v.sort_unstable();
    v.dedup();
    v.len()
}

fn round_trip(format: SaveFormat, img: &Pixels) -> Decoded {
    let bytes = encode_bytes(format, img).unwrap_or_else(|e| panic!("{format:?} {}x{}: {e}", img.width, img.height));
    decode_bytes(&bytes).unwrap_or_else(|e| panic!("{format:?} {}x{} read back: {e}", img.width, img.height))
}

fn assert_same(format: SaveFormat, got: &Decoded, want: &Pixels) {
    assert_eq!((got.image.width, got.image.height), (want.width, want.height), "{format:?}");
    if let Some(i) = got.image.pixels.iter().zip(&want.pixels).position(|(a, b)| a != b) {
        panic!(
            "{format:?} {}x{}: pixel {i} is {:#010x}, written {:#010x}",
            want.width, want.height, got.image.pixels[i], want.pixels[i]
        );
    }
    assert_eq!(got.translucent, want.pixels.iter().any(|&c| c >> 24 != 255), "{format:?} translucency");
}

#[test]
fn lossless_formats_keep_every_pixel() {
    for (w, h) in SIZES {
        for img in [many(w, h), translucent(w, h), few_with_holes(w, h), few(w, h, 2)] {
            for format in [SaveFormat::Png, SaveFormat::Bmp32, SaveFormat::Tiff, SaveFormat::Ico, SaveFormat::Cur] {
                // Icons over 256 pixels shrink (tested below).
                if w <= 256 || !matches!(format, SaveFormat::Ico | SaveFormat::Cur) {
                    assert_same(format, &round_trip(format, &img), &cleared(&img));
                }
            }
            // Without alpha: translucent pixels drawn over white.
            assert_same(SaveFormat::Bmp24, &round_trip(SaveFormat::Bmp24, &img), &util::flatten(&img));
        }
    }
}

#[test]
fn palette_formats_keep_few_colours_exactly() {
    for (w, h) in SIZES {
        for (format, colours) in
            [(SaveFormat::Bmp1, 2), (SaveFormat::Bmp4, 6), (SaveFormat::Bmp8, 6), (SaveFormat::Gif, 6)]
        {
            let img = few(w, h, colours);
            assert_same(format, &round_trip(format, &img), &img);
        }
        // A colour on its own still makes a two-colour bitmap.
        let one = few(w, h, 1);
        assert_same(SaveFormat::Bmp1, &round_trip(SaveFormat::Bmp1, &one), &one);
        // GIF: under half alpha is transparent, the rest over white.
        let img = translucent(w, h);
        let want = image(w, h, |x, y| {
            let c = img.pixels[(y * w + x) as usize];
            if c >> 24 < 128 { 0 } else { util::over_white(c) }
        });
        if distinct(&want) <= 256 {
            assert_same(SaveFormat::Gif, &round_trip(SaveFormat::Gif, &img), &want);
        }
        let img = few_with_holes(w, h);
        assert_same(SaveFormat::Gif, &round_trip(SaveFormat::Gif, &img), &cleared(&img));
    }
}

#[test]
fn palette_formats_reduce_many_colours_to_their_size() {
    for (w, h) in SIZES {
        let img = many(w, h);
        for (format, limit) in
            [(SaveFormat::Bmp1, 2), (SaveFormat::Bmp4, 16), (SaveFormat::Bmp8, 256), (SaveFormat::Gif, 256)]
        {
            let got = round_trip(format, &img);
            assert_eq!((got.image.width, got.image.height), (w, h), "{format:?}");
            assert!(distinct(&got.image) <= limit.min(distinct(&img)), "{format:?}: {} colours", distinct(&got.image));
            assert!(!got.translucent);
        }
    }
}

#[test]
fn jpeg_stays_close() {
    for (w, h) in SIZES {
        for img in [smooth(w, h), few(w, h, 1)] {
            let got = round_trip(SaveFormat::Jpeg, &img);
            assert_eq!((got.image.width, got.image.height), (w, h));
            let (worst, _) = difference(&got.image, &img);
            assert!(worst <= 12, "{w}x{h}: off by {worst}");
            assert!(!got.translucent);
        }
        // Translucent pixels are drawn over white first.
        let img = translucent(w, h);
        let got = round_trip(SaveFormat::Jpeg, &img).image;
        let want = util::flatten(&img);
        let mean =
            got.pixels.iter().zip(&want.pixels).map(|(&a, &b)| difference(&px1(a), &px1(b)).0).sum::<u32>() / (w * h);
        assert!(mean <= 40, "{w}x{h}: off by {mean} on average");
    }
}

fn px1(c: u32) -> Pixels {
    Pixels { width: 1, height: 1, pixels: vec![c] }
}

#[test]
fn png_is_indexed_when_few_colours() {
    let img = few_with_holes(64, 64);
    let indexed = encode_bytes(SaveFormat::Png, &img).unwrap();
    // IHDR's colour type (byte 25) 3 is a palette; tRNS carries its alpha.
    assert_eq!(indexed[25], 3);
    assert!(indexed.windows(4).any(|w| w == b"tRNS"));
    assert_eq!(encode_bytes(SaveFormat::Png, &many(64, 64)).unwrap()[25], 2);
    assert_eq!(encode_bytes(SaveFormat::Png, &translucent(64, 64)).unwrap()[25], 6);
}

#[test]
fn icons_shrink_to_256_and_cursors_have_a_hot_spot() {
    let big = translucent(600, 30);
    let got = round_trip(SaveFormat::Ico, &big);
    assert_eq!((got.image.width, got.image.height), (256, 13));
    let bytes = encode_bytes(SaveFormat::Ico, &many(256, 256)).unwrap();
    // A 256-pixel entry is a PNG.
    assert_eq!(&bytes[22..26], b"\x89PNG");
    assert_same(SaveFormat::Ico, &decode_bytes(&bytes).unwrap(), &many(256, 256));
    let cur = encode_bytes(SaveFormat::Cur, &many(32, 32)).unwrap();
    assert_eq!(&cur[..4], &[0, 0, 2, 0]);
    assert_eq!(&cur[10..14], &[0, 0, 0, 0]);
}

#[test]
fn reading_clears_hidden_colour_and_measures_translucency() {
    let img = Pixels { width: 3, height: 1, pixels: vec![0x0012_3456, 0xFF00_0000, 0xFE00_0000] };
    let d = decode_bytes(&bmp::encode_32(&img)).unwrap();
    assert_eq!(d.image.pixels, [0, 0xFF00_0000, 0xFE00_0000]);
    assert!(d.translucent);
    let d = decode_bytes(&bmp::encode_24(&img)).unwrap();
    assert!(!d.translucent);
}

/// The clipboard's "PNG": what Copy puts there, Paste reads back.
#[test]
fn clipboard_png() {
    let img = translucent(5, 4);
    let png = encode_png_bytes(&img).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    assert_eq!(decode_bytes(&png).unwrap().image.pixels, cleared(&img).pixels);
}

/// A scratch folder for one test, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("paintsimple-codec-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn files_and_messages() {
    let dir = Folder::new("files");
    let path = dir.0.join("picture.png");
    let img = translucent(9, 7);
    encode_file(&path, SaveFormat::Png, &img).unwrap();
    assert_eq!(decode_file(&path).unwrap().image.pixels, cleared(&img).pixels);
    // A reducing save, read back as the save flow does to show it.
    let mono = dir.0.join("mono.bmp");
    encode_file(&mono, SaveFormat::Bmp1, &smooth(20, 20)).unwrap();
    assert_eq!(distinct(&decode_file(&mono).unwrap().image), 2);
    // A Targa without the footer that identifies it is read by extension.
    let mut tga = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 24, 0x20];
    tga.extend_from_slice(&[3, 2, 1]);
    std::fs::write(dir.0.join("old.tga"), &tga).unwrap();
    assert_eq!(decode_file(&dir.0.join("old.tga")).unwrap().image.pixels, [0xFF01_0203]);
    assert_eq!(decode_bytes(&tga).unwrap_err(), NOT_A_PICTURE);
    std::fs::write(dir.0.join("junk.png"), b"not a picture at all").unwrap();
    assert_eq!(decode_file(&dir.0.join("junk.png")).unwrap_err().text, NOT_A_PICTURE);
    assert_eq!(decode_file(&dir.0.join("missing.png")).unwrap_err().text, "The file was not found.");
    let empty = Pixels { width: 0, height: 0, pixels: Vec::new() };
    assert!(encode_bytes(SaveFormat::Png, &empty).is_err());
    assert!(encode_file(&dir.0.join("no such folder").join("x.png"), SaveFormat::Png, &img).is_err());
}

#[test]
fn content_decides_over_extension() {
    let dir = Folder::new("content");
    let img = few(4, 3, 3);
    // A PNG named .bmp, and a QOI named .png (which only the own reader
    // knows), open by their content.
    std::fs::write(dir.0.join("a.bmp"), encode_bytes(SaveFormat::Png, &img).unwrap()).unwrap();
    let mut qoi = b"qoif\0\0\0\x01\0\0\0\x01\x04\x00".to_vec();
    qoi.extend_from_slice(&[0xFE, 1, 2, 3, 0, 0, 0, 0, 0, 0, 0, 1]);
    std::fs::write(dir.0.join("b.png"), &qoi).unwrap();
    assert_eq!(decode_file(&dir.0.join("a.bmp")).unwrap().image.pixels, img.pixels);
    assert_eq!(decode_file(&dir.0.join("b.png")).unwrap().image.pixels, [0xFF01_0203]);
}

/// An icon file of the single-image icons `parts`, in that order.
fn icon_family(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut dir = vec![0, 0, 1, 0, parts.len() as u8, 0];
    let mut at = 6 + 16 * parts.len();
    let mut data = Vec::new();
    for p in parts {
        let mut entry = p[6..22].to_vec();
        let body = &p[22..];
        entry[12..16].copy_from_slice(&(at as u32).to_le_bytes());
        dir.extend(entry);
        data.extend_from_slice(body);
        at += body.len();
    }
    dir.extend(data);
    dir
}

#[test]
fn icons_open_their_largest_image() {
    let small = encode_bytes(SaveFormat::Ico, &few(16, 16, 2)).unwrap();
    let large = encode_bytes(SaveFormat::Ico, &few(48, 48, 3)).unwrap();
    let png = encode_bytes(SaveFormat::Ico, &few(256, 256, 4)).unwrap();
    for order in [[&small, &large], [&large, &small]] {
        let got = decode_bytes(&icon_family(&[order[0].clone(), order[1].clone()])).unwrap();
        assert_eq!(got.image.pixels, few(48, 48, 3).pixels);
    }
    let got = decode_bytes(&icon_family(&[small.clone(), png, large.clone()])).unwrap();
    assert_eq!(got.image.pixels, few(256, 256, 4).pixels);
}

/// RIFF chunks: an id and its body, padded to an even length.
fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
    let mut v = id.to_vec();
    v.extend_from_slice(&(body.len() as u32).to_le_bytes());
    v.extend_from_slice(body);
    if body.len() % 2 == 1 {
        v.push(0);
    }
    v
}

#[test]
fn animated_cursors_open_at_the_first_frame_shown() {
    let frames =
        [encode_bytes(SaveFormat::Cur, &few(8, 8, 1)).unwrap(), encode_bytes(SaveFormat::Cur, &few(8, 8, 2)).unwrap()];
    let mut anih = vec![0u8; 36];
    anih[0] = 36;
    anih[4] = 2;
    anih[8] = 2;
    // AF_ICON | AF_SEQUENCE.
    anih[32] = 3;
    let mut list = b"fram".to_vec();
    for f in &frames {
        list.extend(chunk(b"icon", f));
    }
    let mut body = b"ACON".to_vec();
    body.extend(chunk(b"anih", &anih));
    body.extend(chunk(b"seq ", &[1, 0, 0, 0, 0, 0, 0, 0]));
    body.extend(chunk(b"LIST", &list));
    let ani = chunk(b"RIFF", &body);
    assert_eq!(decode_bytes(&ani).unwrap().image.pixels, few(8, 8, 2).pixels);
}

/// A GIF's first frame is placed on its logical screen, which is
/// transparent where the frame does not cover it.
#[test]
fn gif_frames_sit_on_their_screen() {
    let mut gif = b"GIF89a\x04\x00\x02\x00\x80\x00\x00".to_vec();
    // The global palette: black, red.
    gif.extend_from_slice(&[0, 0, 0, 255, 0, 0]);
    // A 2 x 1 frame at (2, 1), both pixels index 1: LZW codes clear,
    // 1, 1, end in 3 bits each.
    gif.extend_from_slice(&[0x2C, 2, 0, 1, 0, 2, 0, 1, 0, 0]);
    gif.extend_from_slice(&[2, 2, 0x4C, 0x0A, 0, 0x3B]);
    let got = decode_bytes(&gif).unwrap();
    assert_eq!((got.image.width, got.image.height), (4, 2));
    assert_eq!(got.image.pixels, [0, 0, 0, 0, 0, 0, 0xFFFF_0000, 0xFFFF_0000]);
    assert!(got.translucent);
}

#[test]
fn formats_without_a_reader_are_refused_by_name() {
    let message = |b: &[u8]| decode_bytes(b).unwrap_err();
    assert_eq!(message(&[0xFF, 0x0A, 0x08, 0x40]), "paintSimple cannot open JPEG XL pictures.");
    let mut avif = b"\0\0\0\x1Cftypmif1\0\0\0\0mif1avifmiaf".to_vec();
    avif.extend_from_slice(&[0; 32]);
    assert_eq!(message(&avif), "paintSimple cannot open AVIF pictures.");
    avif[20..24].copy_from_slice(b"heic");
    assert_eq!(message(&avif), "paintSimple cannot open HEIF pictures.");
    assert_eq!(message(b"\0\0\0\x10ftypisom\0\0\0\0junkjunk"), NOT_A_PICTURE);
}

#[test]
fn extensions_name_save_formats() {
    let fmt = |p: &str| format_for_path(Path::new(p));
    assert_eq!(fmt("a.BMP"), Some(SaveFormat::Bmp24));
    assert_eq!(fmt("a.jfif"), Some(SaveFormat::Jpeg));
    assert_eq!(fmt("a.cur"), Some(SaveFormat::Cur));
    assert_eq!(fmt("a.webp"), None);
    assert_eq!(fmt("noext"), None);
}

#[test]
fn open_types_list_everything_once() {
    let types = build_open_types();
    let names: Vec<&str> = types.iter().map(|&(n, _)| n).collect();
    assert_eq!(names[..6], ["Bitmap Files", "JPEG", "GIF", "TIFF", "PNG", "Icons and Cursors"]);
    let exts = |name: &str| types.iter().find(|&&(n, _)| n == name).unwrap().1.join(";");
    assert_eq!(exts("Bitmap Files"), "bmp;dib;rle");
    assert_eq!(exts("Icons and Cursors"), "ico;cur;ani;icns");
    assert!(names.contains(&"QOI"));
    let mut all: Vec<&str> = types.iter().flat_map(|(_, e)| e.iter().copied()).collect();
    let n = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), n, "an extension is listed twice");
    assert!(types.iter().any(|&(n, e)| n == "PNG" && e == ["png"]));
    // The list as the dialog shows it.
    let open = open_types();
    assert!(open.iter().any(|(line, _)| line.starts_with("JPEG (*.jpg;*.jpeg;*.jpe;*.jfif")));
    assert!(open.iter().all(|(line, spec)| line.ends_with(&format!(" ({spec})")) && !spec.contains("*.*")));
}

/// A JPEG of `width` x `height` samples in `colour`'s layout.
fn jpeg_of(data: &[u8], width: u16, height: u16, colour: jpeg_encoder::ColorType, progressive: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, 92);
    encoder.set_progressive(progressive);
    encoder.encode(data, width, height, colour).unwrap();
    out
}

/// A PNG of the samples `data`, with an eXIf chunk before or after them.
fn png_of(
    data: &[u8],
    (w, h): (u32, u32),
    colour: png::ColorType,
    depth: png::BitDepth,
    exif: Option<(&[u8], bool)>,
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(colour);
    encoder.set_depth(depth);
    let mut writer = encoder.write_header().unwrap();
    if let Some((block, false)) = exif {
        writer.write_chunk(png::chunk::eXIf, block).unwrap();
    }
    writer.write_image_data(data).unwrap();
    if let Some((block, true)) = exif {
        writer.write_chunk(png::chunk::eXIf, block).unwrap();
    }
    writer.finish().unwrap();
    out
}

/// An EXIF block whose one entry is the orientation.
fn exif_block(orientation: u16, big: bool, prefix: bool) -> Vec<u8> {
    let short = |v: u16| if big { v.to_be_bytes() } else { v.to_le_bytes() };
    let long = |v: u32| if big { v.to_be_bytes() } else { v.to_le_bytes() };
    let mut b = if prefix { b"Exif\0\0".to_vec() } else { Vec::new() };
    b.extend_from_slice(if big { b"MM" } else { b"II" });
    b.extend(short(42));
    b.extend(long(8));
    b.extend(short(1));
    b.extend(short(274));
    b.extend(short(3));
    b.extend(long(1));
    b.extend(short(orientation));
    b.extend([0; 6]);
    b
}

/// `jpeg` with `segment` put in at byte `at`.
fn spliced(jpeg: &[u8], at: usize, segment: &[u8]) -> Vec<u8> {
    [&jpeg[..at], segment, &jpeg[at..]].concat()
}

#[test]
fn exif_orientation_is_applied_to_jpeg_and_png() {
    let samples: Vec<u8> = (0..16 * 8 * 3).map(|i| (i * 5 % 256) as u8).collect();
    let rgb = jpeg_encoder::ColorType::Rgb;
    let jpeg = jpeg_of(&samples, 16, 8, rgb, false);
    let png = |exif: Option<(Vec<u8>, bool)>| {
        let exif = exif.as_ref().map(|(block, after)| (block.as_slice(), *after));
        png_of(&samples, (16, 8), png::ColorType::Rgb, png::BitDepth::Eight, exif)
    };
    let (plain_jpeg, plain_png) = (decode_bytes(&jpeg).unwrap().image, decode_bytes(&png(None)).unwrap().image);
    for n in 1..=8 {
        for (big, flag) in [(false, false), (false, true), (true, false), (true, true)] {
            let block = exif_block(n, big, flag);
            assert_eq!(exif::orientation(&block), Some(u32::from(n)));
            // In a JPEG the block is an APP1 segment, always prefixed.
            let block_in_jpeg = exif_block(n, big, true);
            let mut app1 = vec![0xFF, 0xE1];
            app1.extend((block_in_jpeg.len() as u16 + 2).to_be_bytes());
            app1.extend(block_in_jpeg);
            let got = decode_bytes(&spliced(&jpeg, 2, &app1)).unwrap().image;
            assert_eq!(got, util::orient(plain_jpeg.clone(), u32::from(n)).unwrap(), "JPEG {n} {big}");
            // `flag` puts the PNG's chunk after the pixels.
            let got = decode_bytes(&png(Some((exif_block(n, big, false), flag)))).unwrap().image;
            assert_eq!(got, util::orient(plain_png.clone(), u32::from(n)).unwrap(), "PNG {n} {big} {flag}");
        }
    }
}

#[test]
fn damaged_exif_has_no_orientation() {
    let block = exif_block(6, false, true);
    // Every cut before the entry's end.
    for cut in 0..block.len() - 6 {
        assert_eq!(exif::orientation(&block[..cut]), None, "cut at {cut}");
    }
    let mut far = exif_block(6, false, false);
    far[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(exif::orientation(&far), None);
}

#[test]
fn pictures_cut_short_are_refused() {
    let samples: Vec<u8> = (0..64 * 48 * 3).map(|i| (i * 37 % 251) as u8).collect();
    let rgb = jpeg_encoder::ColorType::Rgb;
    let png = png_of(&samples, (64, 48), png::ColorType::Rgb, png::BitDepth::Eight, None);
    let baseline = jpeg_of(&samples, 64, 48, rgb, false);
    let progressive = jpeg_of(&samples, 64, 48, rgb, true);
    // Stray bytes too: a damaged header must not excuse a missing end.
    let malformed = spliced(&baseline, 20, &[0; 8]);
    for file in [png, baseline, progressive, malformed] {
        for cut in [4, 20, file.len() / 4, file.len() / 2, file.len() * 3 / 4] {
            assert_eq!(decode_bytes(&file[..cut]).unwrap_err(), NOT_A_PICTURE, "cut at {cut} of {}", file.len());
        }
    }
}

/// Strict decoding refuses bytes between the segments; the retry does not.
#[test]
fn a_complete_but_malformed_jpeg_opens() {
    let jpeg = jpeg_of(&[200; 8 * 8], 8, 8, jpeg_encoder::ColorType::Luma, false);
    // After the SOI and the 18 bytes of the APP0 segment.
    assert_eq!(jpeg[20], 0xFF);
    let got = decode_bytes(&spliced(&jpeg, 20, &[0; 8])).unwrap().image;
    assert_eq!(got, decode_bytes(&jpeg).unwrap().image);
}

#[test]
fn sizes_over_the_cap_are_refused() {
    let too_large = "This picture is too large to open.";
    let mut png = Vec::new();
    drop(png::Encoder::new(&mut png, 100_000, 100_000).write_header().unwrap());
    assert_eq!(decode_bytes(&png).unwrap_err(), too_large);
    let mut jpeg = jpeg_of(&[0; 8 * 8], 8, 8, jpeg_encoder::ColorType::Luma, false);
    let frame = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    jpeg[frame + 5..frame + 9].fill(0xFF);
    assert_eq!(decode_bytes(&jpeg).unwrap_err(), too_large);
}

#[test]
fn jpeg_colour_layouts_decode() {
    use jpeg_encoder::ColorType::{Cmyk, CmykAsYcck, Luma, Rgb};
    let check = |colour, sample: &[u8], want: u32| {
        for progressive in [false, true] {
            let got = decode_bytes(&jpeg_of(&sample.repeat(8 * 8), 8, 8, colour, progressive)).unwrap().image;
            assert_eq!((got.width, got.height), (8, 8));
            let (worst, _) = difference(&got, &image(8, 8, |_, _| want));
            assert!(worst <= 4, "{colour:?} {progressive}: {:#010x}", got.pixels[0]);
        }
    };
    check(Luma, &[90], 0xFF5A_5A5A);
    check(Rgb, &[200, 100, 50], 0xFFC8_6432);
    // jpeg-encoder takes ink amounts: full cyan shows no red.
    check(Cmyk, &[255, 0, 0, 0], 0xFF00_FFFF);
    check(CmykAsYcck, &[255, 0, 0, 0], 0xFF00_FFFF);
}

#[test]
fn png_colour_layouts_decode() {
    use png::BitDepth::{Eight, Sixteen};
    let open = |bytes: Vec<u8>| decode_bytes(&bytes).unwrap().image.pixels;
    let deep = png_of(&[0x12, 0xFF, 0x34, 0xFF, 0x56, 0xFF], (1, 1), png::ColorType::Rgb, Sixteen, None);
    assert_eq!(open(deep), [0xFF12_3456]);
    let grey = png_of(&[7, 200], (2, 1), png::ColorType::Grayscale, Eight, None);
    assert_eq!(open(grey), [0xFF07_0707, 0xFFC8_C8C8]);
    let grey_alpha = png_of(&[7, 128, 200, 255], (2, 1), png::ColorType::GrayscaleAlpha, Eight, None);
    assert_eq!(open(grey_alpha), [0x8007_0707, 0xFFC8_C8C8]);
    // Adam7, which the encoder does not write: each pass's rows, every row
    // behind a filter byte of 0.
    let mut rows = Vec::new();
    for (x0, y0, dx, dy) in
        [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
    {
        for y in (y0..8).step_by(dy) {
            rows.push(0);
            rows.extend((x0..8).step_by(dx).map(|x| (y * 8 + x) as u8));
        }
    }
    let mut info = png::Info::with_size(8, 8);
    info.color_type = png::ColorType::Grayscale;
    info.interlaced = true;
    let mut interlaced = Vec::new();
    let mut writer = png::Encoder::with_info(&mut interlaced, info).unwrap().write_header().unwrap();
    writer.write_chunk(png::chunk::IDAT, &miniz_oxide::deflate::compress_to_vec_zlib(&rows, 6)).unwrap();
    writer.finish().unwrap();
    // IHDR's last byte of data: interlaced.
    assert_eq!(interlaced[28], 1);
    assert_eq!(open(interlaced), (0..64).map(|v| 0xFF00_0000 | (v * 0x01_0101)).collect::<Vec<_>>());
}

/// A little-endian TIFF of the strips given, its directory at the end.
/// Each tag is (number, type, values), 3 a SHORT and 4 a LONG; the strips'
/// offsets (unless the picture is in tiles) and their lengths, unless given,
/// are added.
fn tiff_of((width, height): (u32, u32), tags: &[(u16, u16, &[u32])], strips: &[&[u8]]) -> Vec<u8> {
    let mut out = b"II*\0\0\0\0\0".to_vec();
    let (mut offsets, mut counts) = (Vec::new(), Vec::new());
    for strip in strips {
        offsets.push(out.len() as u32);
        counts.push(strip.len() as u32);
        out.extend_from_slice(strip);
    }
    let mut all: Vec<(u16, u16, Vec<u32>)> = tags.iter().map(|&(t, k, v)| (t, k, v.to_vec())).collect();
    all.extend([(256, 4, vec![width]), (257, 4, vec![height])]);
    if !tags.iter().any(|t| t.0 == 324) {
        all.push((273, 4, offsets));
        if !tags.iter().any(|t| t.0 == 279) {
            all.push((279, 4, counts));
        }
    }
    all.sort_by_key(|t| t.0);
    let mut directory = (all.len() as u16).to_le_bytes().to_vec();
    for (tag, kind, values) in all {
        let mut field: Vec<u8> =
            values.iter().flat_map(|v| v.to_le_bytes().into_iter().take(if kind == 3 { 2 } else { 4 })).collect();
        if field.len() > 4 {
            let at = out.len() as u32;
            out.append(&mut field);
            field.extend(at.to_le_bytes());
        }
        field.resize(4, 0);
        directory.extend(tag.to_le_bytes());
        directory.extend(kind.to_le_bytes());
        directory.extend((values.len() as u32).to_le_bytes());
        directory.extend(field);
    }
    let at = out.len() as u32;
    out[4..8].copy_from_slice(&at.to_le_bytes());
    out.extend(directory);
    out.extend([0; 4]);
    out
}

#[test]
fn tiff_layouts_decode() {
    let open = |bytes: Vec<u8>| decode_bytes(&bytes).unwrap().image.pixels;
    let rgb = |bits: &'static [u32]| [(258, 3, bits), (262, 3, &[2][..]), (277, 3, &[3][..])];
    // 16 bits: the high byte of each sample.
    let deep = tiff_of((1, 1), &rgb(&[16, 16, 16]), &[&[0xFF, 0x12, 0x00, 0x34, 0x80, 0x56]]);
    assert_eq!(open(deep), [0xFF12_3456]);
    // Planar: a strip for each sample.
    let [a, b, c] = rgb(&[8, 8, 8]);
    let planar = tiff_of((2, 1), &[a, b, c, (284, 3, &[2])], &[&[1, 2], &[3, 4], &[5, 6]]);
    assert_eq!(open(planar), [0xFF01_0305, 0xFF02_0406]);
    // Palettes of 8 and 4 bits: all the reds, then the greens, the blues.
    for (bits, indices) in [(8u32, &[2u8, 1, 0][..]), (4, &[0x21, 0x00])] {
        let mut map = vec![0; 3 << bits];
        map[1] = 0xFFFF;
        map[(1 << bits) + 2] = 0xABAB;
        let palette = tiff_of((3, 1), &[(258, 3, &[bits]), (262, 3, &[3]), (320, 3, &map)], &[indices]);
        assert_eq!(open(palette), [0xFF00_AB00, 0xFFFF_0000, 0xFF00_0000], "{bits} bits");
    }
    // One bit, white is zero; each row ends on a byte.
    let bilevel = tiff_of((9, 2), &[(258, 3, &[1]), (262, 3, &[0])], &[&[0x80, 0x80, 0x00, 0x00]]);
    let got = open(bilevel);
    assert_eq!([got[0], got[1], got[8], got[9]], [0xFF00_0000, 0xFFFF_FFFF, 0xFF00_0000, 0xFFFF_FFFF]);
    // Associated alpha is divided out again.
    let [a, b, _] = rgb(&[8, 8, 8, 8]);
    let tags = [a, b, (277, 3, &[4]), (338, 3, &[1])];
    assert_eq!(open(tiff_of((1, 1), &tags, &[&[64, 32, 0, 128]])), [0x8080_4000]);
    let grey_alpha = [(258, 3, &[8, 8][..]), (262, 3, &[1]), (277, 3, &[2]), (338, 3, &[2])];
    assert_eq!(open(tiff_of((1, 1), &grey_alpha, &[&[7, 128]])), [0x8007_0707]);
    let cmyk = [(258, 3, &[8, 8, 8, 8][..]), (262, 3, &[5]), (277, 3, &[4])];
    assert_eq!(open(tiff_of((2, 1), &cmyk, &[&[255, 0, 0, 0, 0, 0, 0, 255]])), [0xFF00_FFFF, 0xFF00_0000]);
}

#[test]
fn tiff_layouts_that_are_not_decoded_say_so() {
    let message = |tags: &[(u16, u16, &[u32])]| decode_bytes(&tiff_of((1, 1), tags, &[&[0; 8]])).unwrap_err();
    let unsupported = "paintSimple cannot open this kind of TIFF picture.";
    let grey = |bits: &'static [u32]| [(258, 3, bits), (262, 3, &[1][..])];
    let [a, b] = grey(&[32]);
    assert_eq!(message(&[a, b, (339, 3, &[3])]), unsupported, "floating point");
    assert_eq!(message(&grey(&[12])), unsupported, "12 bits");
    let [a, b] = grey(&[8]);
    assert_eq!(message(&[a, b, (259, 3, &[34925])]), unsupported, "LZMA");
    assert_eq!(message(&[a, b, (266, 3, &[2])]), unsupported, "fill order");
    assert_eq!(message(&[(258, 3, &[8, 8, 8]), (262, 3, &[8]), (277, 3, &[3])]), unsupported, "CIE L*a*b*");
    assert_eq!(message(&[(258, 3, &[8; 6]), (262, 3, &[1]), (277, 3, &[6])]), unsupported, "6 samples");
    // A plane of one 16 x 16 tile for each sample, the first at byte 8.
    let tiles = [
        (258, 3, &[8, 8, 8][..]),
        (262, 3, &[2]),
        (277, 3, &[3]),
        (284, 3, &[2]),
        (322, 3, &[16]),
        (323, 3, &[16]),
        (324, 4, &[8, 264, 520]),
        (325, 4, &[256, 256, 256]),
    ];
    let planar_tiles = tiff_of((2, 2), &tiles, &[&[0; 768]]);
    assert_eq!(decode_bytes(&planar_tiles).unwrap_err(), unsupported, "planar tiles");
}

/// A lossless WebP of `img`, with an EXIF block when given.
fn webp_of(img: &Pixels, exif: Option<Vec<u8>>) -> Vec<u8> {
    let data: Vec<u8> =
        img.pixels.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]).collect();
    let mut out = Vec::new();
    let mut encoder = image_webp::WebPEncoder::new(&mut out);
    if let Some(block) = exif {
        encoder.set_exif_metadata(block);
    }
    encoder.encode(&data, img.width, img.height, image_webp::ColorType::Rgba8).unwrap();
    out
}

#[test]
fn exif_orientation_is_applied_to_tiff_and_webp() {
    let img = many(3, 2);
    let samples: Vec<u8> = img.pixels.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect();
    for n in 1..=8 {
        let want = util::orient(img.clone(), n).unwrap();
        let tags = [(258, 3, &[8, 8, 8][..]), (262, 3, &[2]), (274, 3, &[n]), (277, 3, &[3])];
        assert_eq!(decode_bytes(&tiff_of((3, 2), &tags, &[&samples])).unwrap().image, want, "TIFF {n}");
        let webp = webp_of(&img, Some(exif_block(n as u16, false, false)));
        assert_eq!(decode_bytes(&webp).unwrap().image, want, "WebP {n}");
    }
}

/// 16 x 16 pixels of 0xC86432, lossy, made by ffmpeg's libwebp.
const LOSSY_WEBP: &[u8] = b"RIFF\x3e\0\0\0WEBPVP8 \x32\0\0\0\
    \xf0\x01\x00\x9d\x01\x2a\x10\x00\x10\x00\x00\xc0\x12\x25\xa0\x02\x74\xba\x01\xf8\x00\x04\x4c\x00\x00\
    \xfe\xda\x26\xff\xee\x9e\xbd\xa7\xaf\x69\xeb\xf9\x83\xff\xf1\x95\x3e\x40\x7f\xc6\x54\xff\x8b\x98\x00";

/// The same at half alpha: an extended file with an ALPH chunk.
const LOSSY_ALPHA_WEBP: &[u8] = b"RIFF\x62\0\0\0WEBPVP8X\x0a\0\0\0\x10\0\0\0\x0f\0\0\x0f\0\0\
    ALPH\x0a\0\0\0\x01\x07\xd0\xbf\x88\x08\x44\x44\xff\x03VP8 \x32\0\0\0\
    \xd0\x01\x00\x9d\x01\x2a\x10\x00\x10\x00\x00\xc0\x12\x25\xa0\x02\x74\xba\x01\xf8\x00\x03\xb0\x00\xfe\
    \xda\x26\xff\xee\xf3\x7e\xd3\xd7\xb4\xf5\xfd\x4c\xff\xf8\xca\x9f\x20\x3f\xe3\x2a\x7f\xc5\xcc\x00\x00";

/// A RIFF file of the chunks given.
fn riff(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut body = b"WEBP".to_vec();
    for (name, data) in chunks {
        body.extend_from_slice(*name);
        body.extend((data.len() as u32).to_le_bytes());
        body.extend_from_slice(data);
        body.resize(body.len() + data.len() % 2, 0);
    }
    [b"RIFF".as_slice(), &(body.len() as u32).to_le_bytes(), &body].concat()
}

#[test]
fn webp_layouts_decode() {
    let img = translucent(16, 16);
    assert_same(SaveFormat::Png, &decode_bytes(&webp_of(&img, None)).unwrap(), &cleared(&img));
    for (bytes, alpha) in [(LOSSY_WEBP, 255), (LOSSY_ALPHA_WEBP, 128)] {
        let got = decode_bytes(bytes).unwrap().image;
        assert_eq!((got.width, got.height), (16, 16));
        let (worst, _) = difference(&got, &image(16, 16, |_, _| alpha << 24 | 0xC8_6432));
        assert!(worst <= 6, "alpha {alpha}: {:#010x}", got.pixels[0]);
    }
    // An animation: a 2 x 2 first frame at (2, 0) of a 4 x 2 canvas, then
    // another, which is not shown.
    let frame = |img: &Pixels, x: u8| {
        let mut data = vec![x, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 100, 0, 0, 2];
        data.extend_from_slice(&webp_of(img, None)[12..]);
        data
    };
    let (first, second) = (frame(&few(2, 2, 3), 1), frame(&few(2, 2, 1), 0));
    let animation = riff(&[
        (b"VP8X", &[0x12, 0, 0, 0, 3, 0, 0, 1, 0, 0]),
        (b"ANIM", &[0; 6]),
        (b"ANMF", &first),
        (b"ANMF", &second),
    ]);
    let got = decode_bytes(&animation).unwrap().image;
    let want = image(4, 2, |x, y| if x < 2 { 0 } else { few(2, 2, 3).pixels[(y * 2 + x - 2) as usize] });
    assert_eq!(got, want);
}

#[test]
fn gif_tiff_and_webp_cut_short_are_refused() {
    let img = many(64, 48);
    let gif = encode_bytes(SaveFormat::Gif, &img).unwrap();
    let tiff = encode_bytes(SaveFormat::Tiff, &img).unwrap();
    let webp = webp_of(&img, None);
    for file in [&gif[..], &tiff, &webp, LOSSY_WEBP, LOSSY_ALPHA_WEBP] {
        for cut in [4, 20, file.len() / 4, file.len() / 2, file.len() * 3 / 4, file.len() - 6] {
            assert_eq!(decode_bytes(&file[..cut]).unwrap_err(), NOT_A_PICTURE, "cut at {cut} of {}", file.len());
        }
    }
    // A strip said to end past the file, its directory intact.
    let tags = [(258, 3, &[8][..]), (262, 3, &[1]), (279, 4, &[1000])];
    assert_eq!(decode_bytes(&tiff_of((2, 1), &tags, &[&[1, 2]])).unwrap_err(), NOT_A_PICTURE);
}

#[test]
fn gif_tiff_and_webp_over_the_cap_are_refused() {
    let too_large = "This picture is too large to open.";
    // A 65535 x 65535 screen, then a frame of one pixel.
    let gif = b"GIF89a\xff\xff\xff\xff\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
    assert_eq!(decode_bytes(gif).unwrap_err(), too_large);
    let tiff = tiff_of((100_000, 100_000), &[(258, 3, &[8]), (262, 3, &[1])], &[&[0]]);
    assert_eq!(decode_bytes(&tiff).unwrap_err(), too_large);
    // A canvas of 100000 x 100000.
    let data = webp_of(&few(1, 1, 1), None);
    let size = [0x9F, 0x86, 0x01];
    let header = [[0; 4].as_slice(), &size, &size].concat();
    assert_eq!(decode_bytes(&riff(&[(b"VP8X", &header), (b"VP8L", &data[20..])])).unwrap_err(), too_large);
}

#[test]
fn open_types_list_webp_by_name() {
    let names: Vec<&str> = build_open_types().iter().map(|&(n, _)| n).collect();
    let rest: Vec<String> = names[6..].iter().map(|n| n.to_ascii_lowercase()).collect();
    assert!(rest.is_sorted() && rest.iter().any(|n| n == "webp"), "{names:?}");
}

/// Cross-checks the readers against ImageMagick: for every file in the
/// folder `CODEC_CROSSCHECK_DIR` that has a `<file>.ref.pam` beside it
/// (ImageMagick's decoding, made with `magick "<file>[0]" -colorspace
/// sRGB -alpha on -depth 8 "PAM:<file>.ref.pam"`), decodes the file and
/// prints the largest difference from the reference. `cargo test -p
/// paintsimple crosscheck -- --ignored --nocapture`.
#[test]
#[ignore = "needs a folder of files made by ImageMagick"]
fn crosscheck() {
    let dir = std::env::var("CODEC_CROSSCHECK_DIR").expect("CODEC_CROSSCHECK_DIR names the folder");
    let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    names.sort();
    for path in names {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let reference = path.with_file_name(format!("{name}.ref.pam"));
        if !reference.exists() {
            continue;
        }
        let want = finish(pnm::decode(&std::fs::read(&reference).unwrap()).unwrap()).image;
        let got = match decode_file(&path) {
            Ok(d) => d.image,
            Err(e) => {
                println!("{name:24} FAILED: {e}");
                continue;
            }
        };
        if (got.width, got.height) != (want.width, want.height) {
            println!("{name:24} size {}x{}, ImageMagick {}x{}", got.width, got.height, want.width, want.height);
            continue;
        }
        let (worst, differing) = difference(&got, &want);
        println!("{name:24} largest difference {worst:3}, {differing} pixels over 2");
    }
}

/// The largest channel difference between two pictures, colour weighed
/// by alpha (a nearly transparent pixel's colour hardly shows), and how
/// many pixels differ by more than 2.
fn difference(a: &Pixels, b: &Pixels) -> (u32, usize) {
    let mut worst = 0;
    let mut differing = 0;
    for (&p, &q) in a.pixels.iter().zip(&b.pixels) {
        let ch = |c: u32, s: u32| (c >> s) & 0xFF;
        let alpha = ch(p, 24).abs_diff(ch(q, 24));
        let weight = ch(p, 24).min(ch(q, 24));
        let colour = [16, 8, 0].iter().map(|&s| ch(p, s).abs_diff(ch(q, s)) * weight / 255).max().unwrap();
        let d = alpha.max(colour);
        worst = worst.max(d);
        differing += usize::from(d > 2);
    }
    (worst, differing)
}

#[test]
fn difference_weighs_colour_by_alpha() {
    assert_eq!(
        difference(
            &image(2, 1, |x, _| [0xFF00_0000, 0][x as usize]),
            &image(2, 1, |x, _| [0xFF00_0010, 0xFF][x as usize])
        ),
        (16, 1)
    );
    assert_eq!(difference(&px1(0x0100_0000), &px1(0x01FF_FFFF)), (1, 0));
}
