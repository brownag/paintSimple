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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
#[ignore = "PNG, JPEG, GIF and TIFF arrive in milestone 2"]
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
