//! The bitmaps the chrome and the pointer shapes are drawn from:
//! paintSimple's own art (tools/art/sprites.py), embedded as
//! palette-and-index arrays that `assets/convert.py` writes from the PNGs,
//! so nothing is decoded at start-up. `assets/MANIFEST.md` records where
//! each one came from.

use crate::shared::Icons;

/// An embedded bitmap: `w` x `h` indices into a palette of `0xAARRGGBB`
/// colours, in which every transparent pixel is `0`.
pub struct Sprite {
    pub w: i32,
    pub h: i32,
    palette: &'static [u8],
    index: &'static [u8],
}

impl Sprite {
    /// Reads an `.idx` file (format in `assets/convert.py`). Every sprite
    /// is a constant, so a malformed file fails the build.
    const fn parse(b: &'static [u8]) -> Sprite {
        assert!(b.len() >= 6, "an .idx file starts with a 6-byte header");
        let w = u16::from_le_bytes([b[0], b[1]]) as usize;
        let h = u16::from_le_bytes([b[2], b[3]]) as usize;
        let n = u16::from_le_bytes([b[4], b[5]]) as usize;
        let (_, rest) = b.split_at(6);
        assert!(rest.len() >= 4 * n, "the palette is cut short");
        let (palette, index) = rest.split_at(4 * n);
        assert!(index.len() == w * h, "the pixels do not fill width x height");
        let mut i = 0;
        while i < index.len() {
            assert!((index[i] as usize) < n, "an index past the palette");
            i += 1;
        }
        Sprite { w: w as i32, h: h as i32, palette, index }
    }

    /// The colour at `(x, y)`, inside the sprite.
    pub fn at(&self, x: i32, y: i32) -> u32 {
        let i = self.index[(y * self.w + x) as usize] as usize * 4;
        u32::from_le_bytes([self.palette[i], self.palette[i + 1], self.palette[i + 2], self.palette[i + 3]])
    }
}

macro_rules! sprite {
    ($path:literal) => {
        Sprite::parse(include_bytes!(concat!("../assets/art/", $path, ".idx")))
    };
}

/// The 16 tool icons, 16 x 16 each, in `ToolId::ALL`'s order.
pub static TOOLS: Sprite = sprite!("tools");
/// [`TOOLS`] for Classic Dark and for Occult.
pub static TOOLS_DARK: Sprite = sprite!("dark/tools");
pub static TOOLS_OCCULT: Sprite = sprite!("occult/tools");
/// 1x, 2x, 6x and 8x, 23 x 9 each.
pub static MAGNIFICATION: Sprite = sprite!("options-magnification");
/// The three airbrush sizes, 24 x 24 each.
pub static AIRBRUSH_SIZES: Sprite = sprite!("options-airbrush-size");
/// Opaque above transparent, 35 x 23 each, sharing row 22.
pub static TRANSPARENCY: Sprite = sprite!("options-transparency");
/// [`TRANSPARENCY`] for Occult; Classic Dark keeps the classic one, as
/// jspaint's dark theme does.
pub static TRANSPARENCY_OCCULT: Sprite = sprite!("occult/options-transparency");

/// The tool icons a theme draws.
pub fn tools(icons: Icons) -> &'static Sprite {
    match icons {
        Icons::Classic => &TOOLS,
        Icons::Dark => &TOOLS_DARK,
        Icons::Occult => &TOOLS_OCCULT,
    }
}

/// The opaque and transparent pictures a theme draws.
pub fn transparency(icons: Icons) -> &'static Sprite {
    match icons {
        Icons::Classic | Icons::Dark => &TRANSPARENCY,
        Icons::Occult => &TRANSPARENCY_OCCULT,
    }
}

/// The program's icon, 16 x 16 and 32 x 32.
pub static ICON_16: Sprite = sprite!("icon-16");
pub static ICON_32: Sprite = sprite!("icon-32");
/// The message boxes' icons, 32 x 32 each.
pub static ICON_QUESTION: Sprite = sprite!("message-question");
pub static ICON_WARNING: Sprite = sprite!("message-warning");
pub static ICON_ERROR: Sprite = sprite!("message-error");
pub static ICON_INFORMATION: Sprite = sprite!("message-information");
/// The Fonts toolbar's Bold, Italic and Underline pictures, 16 x 15
/// each, left to right.
pub static TEXT_TOOLS: Sprite = sprite!("text-tools");
/// The Stretch and Skew dialog's pictures, 32 x 32 each.
pub static STRETCH_X: Sprite = sprite!("transforms/stretch-x");
pub static STRETCH_Y: Sprite = sprite!("transforms/stretch-y");
pub static SKEW_X: Sprite = sprite!("transforms/skew-x");
pub static SKEW_Y: Sprite = sprite!("transforms/skew-y");

pub static CURSOR_PRECISE: Sprite = sprite!("cursors/precise");
pub static CURSOR_PRECISE_DOTTED: Sprite = sprite!("cursors/precise-dotted");
pub static CURSOR_PENCIL: Sprite = sprite!("cursors/pencil");
pub static CURSOR_FILL: Sprite = sprite!("cursors/fill-bucket");
pub static CURSOR_PICKER: Sprite = sprite!("cursors/eye-dropper");
pub static CURSOR_MAGNIFIER: Sprite = sprite!("cursors/magnifier");
pub static CURSOR_AIRBRUSH: Sprite = sprite!("cursors/airbrush");

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes the chrome's source rectangles assume.
    #[test]
    fn sprite_sizes() {
        for t in [&TOOLS, &TOOLS_DARK, &TOOLS_OCCULT] {
            assert_eq!((t.w, t.h), (256, 16));
        }
        assert_eq!((MAGNIFICATION.w, MAGNIFICATION.h), (92, 9));
        assert_eq!((AIRBRUSH_SIZES.w, AIRBRUSH_SIZES.h), (72, 24));
        for t in [&TRANSPARENCY, &TRANSPARENCY_OCCULT] {
            assert_eq!((t.w, t.h), (35, 45));
        }
        assert_eq!((ICON_16.w, ICON_16.h), (16, 16));
        assert_eq!((ICON_32.w, ICON_32.h), (32, 32));
        assert_eq!((TEXT_TOOLS.w, TEXT_TOOLS.h), (48, 15));
        for c in [&ICON_QUESTION, &ICON_WARNING, &ICON_ERROR, &ICON_INFORMATION] {
            assert_eq!((c.w, c.h), (32, 32));
        }
        for c in [&STRETCH_X, &STRETCH_Y, &SKEW_X, &SKEW_Y] {
            assert_eq!((c.w, c.h), (32, 32));
        }
        for c in [
            &CURSOR_PRECISE,
            &CURSOR_PRECISE_DOTTED,
            &CURSOR_PENCIL,
            &CURSOR_FILL,
            &CURSOR_PICKER,
            &CURSOR_MAGNIFIER,
            &CURSOR_AIRBRUSH,
        ] {
            assert_eq!((c.w, c.h), (32, 32));
        }
    }

    /// Pixels as the PNGs hold them: the pencil icon's top-left
    /// transparent, the magnifier option's "1" black.
    #[test]
    fn sprite_pixels() {
        assert_eq!(TOOLS.at(0, 0), 0);
        assert_eq!(MAGNIFICATION.at(3, 1), 0xFF00_0000);
        // Every pixel is opaque or exactly 0, as convert.py promises.
        for t in [&TOOLS, &TOOLS_DARK, &TOOLS_OCCULT] {
            for y in 0..t.h {
                for x in 0..t.w {
                    let c = t.at(x, y);
                    assert!(c == 0 || c >> 24 == 0xFF, "{x},{y}: {c:08X}");
                }
            }
        }
    }

    /// Every bitmap in assets/art has a row in the manifest, which records
    /// where each one came from.
    #[test]
    fn manifest_lists_every_asset() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let manifest = std::fs::read_to_string(dir.join("MANIFEST.md")).unwrap();
        let mut stack = vec![dir.join("art")];
        let mut seen = 0;
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let rel = p.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/");
                let png = rel.replace(".idx", ".png");
                assert!(manifest.contains(&format!("| `{png}` |")), "{rel} has no row in MANIFEST.md");
                seen += 1;
            }
        }
        assert!(seen >= 32, "found {seen} files");
    }
}
