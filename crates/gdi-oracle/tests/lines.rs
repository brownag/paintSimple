//! One-pixel lines against GDI's `LineTo` with a cosmetic pen.

#![cfg(windows)]

mod common;

use common::{MILLION, cases};
use gdi_oracle::{Canvas, Pen, Rng, Shape};
use paint_core::raster::line::{segment, segment_fix};
use paint_core::{Mask, Rect};

const SIZE: i32 = 48;

/// Whole-pixel segments, inside the canvas and across its edges, short
/// and long, every direction.
fn integer_segments(n: usize, seed: u64) {
    let mut c = Canvas::new(SIZE, SIZE);
    cases("integer segments", seed, n, |rng: &mut Rng| {
        let reach = if rng.chance(1, 8) { 400 } else { SIZE + 8 };
        let mut pt = || (rng.range(-8, reach), rng.range(-8, reach));
        let (a, b) = (pt(), pt());
        let g = c.draw(Pen::Solid(1), None, &Shape::LineTo(a.0, a.1, b.0, b.1));
        let mut m = Mask::new(Rect::new(0, 0, SIZE, SIZE));
        segment(a.0, a.1, b.0, b.1, &mut m);
        let d = g.diff(&m);
        (!d.is_empty()).then(|| format!("{a:?} -> {b:?}: {} px, e.g. {:?}", d.len(), d[0]))
    });
}

/// 28.4 segments (`GM_ADVANCED` keeps the fractions), with a share of
/// exact diagonals, whose ties follow their own rule.
fn fractional_segments(n: usize, seed: u64) {
    let mut f = Canvas::new_fix(SIZE, SIZE);
    f.set_advanced(true);
    cases("fractional segments", seed, n, |rng: &mut Rng| {
        let reach = if rng.chance(1, 4) { 16 * 2 } else { 16 * 14 };
        let (ax, ay) = (rng.range(16 * 6, 16 * 42), rng.range(16 * 6, 16 * 42));
        let (bx, by) = if rng.chance(1, 3) {
            let k = rng.range(-reach, reach);
            (ax + k, if rng.chance(1, 2) { ay + k } else { ay - k })
        } else {
            (ax + rng.range(-reach, reach), ay + rng.range(-reach, reach))
        };
        let g = f.draw(Pen::Solid(1), None, &Shape::LineTo(ax, ay, bx, by));
        let mut m = Mask::new(Rect::new(0, 0, SIZE, SIZE));
        segment_fix(ax, ay, bx, by, &mut m);
        let d = g.diff(&m);
        (!d.is_empty()).then(|| format!("({ax},{ay}) -> ({bx},{by}) in 1/16 px: {} px, e.g. {:?}", d.len(), d[0]))
    });
}

#[test]
fn integer_segments_match() {
    integer_segments(50_000, 1);
}

#[test]
fn fractional_segments_match() {
    fractional_segments(50_000, 2);
}

#[test]
#[ignore = "a million cases; run with --ignored"]
fn integer_segments_match_million() {
    integer_segments(MILLION, 11);
}

#[test]
#[ignore = "a million cases; run with --ignored"]
fn fractional_segments_match_million() {
    fractional_segments(MILLION, 12);
}
