//! The pointer shapes over the canvas: the tools' cursors (`art`), each
//! enlarged to the UI scale with nearest-neighbour. The arrow, the I-beam
//! and the move and resize pointers are the system's, which follow the
//! user's pointer size and colour settings.

use paint_core::editor::Cursor;

use crate::art::{self, Sprite};

/// The tools' cursors and their hotspots, in the order of [`slot`]. The
/// hotspots are where tools/art/sprites.py's `CURSORS` puts each drawing's
/// point; a test reads that table, so the two cannot drift apart.
const ART: [(&Sprite, i32, i32); 7] = [
    (&art::CURSOR_PRECISE, 16, 16),
    (&art::CURSOR_PRECISE_DOTTED, 16, 16),
    (&art::CURSOR_PENCIL, 9, 24),
    (&art::CURSOR_FILL, 21, 25),
    (&art::CURSOR_PICKER, 9, 25),
    (&art::CURSOR_MAGNIFIER, 14, 14),
    (&art::CURSOR_AIRBRUSH, 10, 12),
];

/// The index in [`ART`] of a shape drawn from the app's art; `None` for
/// the system's.
fn slot(c: Cursor) -> Option<usize> {
    Some(match c {
        Cursor::Arrow
        | Cursor::IBeam
        | Cursor::Move
        | Cursor::SizeNS
        | Cursor::SizeWE
        | Cursor::SizeNWSE
        | Cursor::SizeNESW => return None,
        Cursor::Cross => 0,
        Cursor::DottedCross => 1,
        Cursor::Pencil => 2,
        Cursor::Fill => 3,
        Cursor::Picker => 4,
        Cursor::Magnifier => 5,
        Cursor::Airbrush => 6,
    })
}

/// A pointer drawn from the app's art: `w` x `h` pixels of `0xAARRGGBB`,
/// with the point it points with at `hot`.
pub struct Drawn {
    pub w: i32,
    pub h: i32,
    pub hot: (i32, i32),
    pub pixels: Vec<u32>,
}

/// `c`'s sprite enlarged `s` times, hotspot at the centre of the enlarged
/// hotspot pixel; `None` for the system's shapes.
pub fn drawn(c: Cursor, s: i32) -> Option<Drawn> {
    let (sprite, hx, hy) = ART[slot(c)?];
    let (w, h) = (sprite.w * s, sprite.h * s);
    let pixels = (0..h).flat_map(|y| (0..w).map(move |x| sprite.at(x / s, y / s))).collect();
    Some(Drawn { w, h, hot: (hx * s + (s - 1) / 2, hy * s + (s - 1) / 2), pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hotspots are the points the drawings were made around, as
    /// tools/art/sprites.py's `CURSORS` gives them.
    #[test]
    fn hotspots_are_where_the_drawings_point() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/art/sprites.py");
        let src = std::fs::read_to_string(path).unwrap();
        let names = ["precise", "precise-dotted", "pencil", "fill-bucket", "eye-dropper", "magnifier", "airbrush"];
        for (name, &(_, hx, hy)) in names.iter().zip(&ART) {
            let key = format!("\"{name}\": ((");
            let at = src.find(&key).unwrap_or_else(|| panic!("{name} is not in CURSORS")) + key.len();
            let point: Vec<i32> =
                src[at..].split(')').next().unwrap().split(',').map(|n| n.trim().parse().unwrap()).collect();
            assert_eq!(point, [hx, hy], "{name}");
        }
    }

    /// Each cursor is its sprite enlarged pixel for pixel, with the
    /// hotspot on the enlarged hotspot pixel.
    #[test]
    fn cursors_are_the_art_enlarged() {
        use Cursor::*;
        let shapes = [Cross, DottedCross, Pencil, Fill, Picker, Magnifier, Airbrush];
        for s in [1, 2, 3] {
            for (c, &(sprite, hx, hy)) in shapes.into_iter().zip(&ART) {
                let d = drawn(c, s).expect("cursor drawn");
                assert_eq!((d.hot.0 / s, d.hot.1 / s), (hx, hy));
                assert_eq!((d.w, d.h), (32 * s, 32 * s));
                assert_eq!(d.pixels.len(), (d.w * d.h) as usize);
                for y in 0..d.h {
                    for x in 0..d.w {
                        let want = sprite.at(x / s, y / s);
                        assert_eq!(d.pixels[(y * d.w + x) as usize], want, "scale {s} at {x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_systems_shapes_are_not_drawn() {
        use Cursor::*;
        for c in [Arrow, IBeam, Move, SizeNS, SizeWE, SizeNWSE, SizeNESW] {
            assert!(drawn(c, 1).is_none());
        }
    }
}
