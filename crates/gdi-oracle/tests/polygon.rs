//! Polygon fills (no pen) against GDI's `Polygon`, both fill modes.

#![cfg(windows)]

mod common;

use common::{MILLION, cases};
use gdi_oracle::{Canvas, FillMode, Pen, Rng, Shape};
use paint_core::raster::polygon::{FillRule, fill};
use paint_core::{Mask, Rect};

const SIZE: i32 = 48;

/// Self-intersecting polygons of 3 to 7 vertices, half with whole-pixel
/// vertices (`GM_COMPATIBLE`) and half in 28.4 (`GM_ADVANCED`), crossing
/// the canvas edges.
fn polygons(n: usize, seed: u64) {
    let mut c = Canvas::new(SIZE, SIZE);
    let mut f = Canvas::new_fix(SIZE, SIZE);
    f.set_advanced(true);
    let clip = Rect::new(0, 0, SIZE, SIZE);
    cases("polygons", seed, n, |rng: &mut Rng| {
        let fractional = rng.chance(1, 2);
        let nv = rng.range(3, 7) as usize;
        let scale = if fractional { 1 } else { 16 };
        let lo = -6 * 16 / scale;
        let hi = (SIZE + 6) * 16 / scale;
        let pts: Vec<(i32, i32)> = (0..nv).map(|_| (rng.range(lo, hi), rng.range(lo, hi))).collect();
        let (mode, rule) = if rng.chance(1, 2) {
            (FillMode::Alternate, FillRule::EvenOdd)
        } else {
            (FillMode::Winding, FillRule::NonZero)
        };
        let shape = Shape::Polygon(pts.clone());
        let g = if fractional { f.draw(Pen::Null, Some(mode), &shape) } else { c.draw(Pen::Null, Some(mode), &shape) };
        let fix: Vec<(i32, i32)> = pts.iter().map(|&(x, y)| (x * scale, y * scale)).collect();
        let mut m = Mask::new(clip);
        fill(&[&fix], rule, clip, &mut m);
        let d = g.diff(&m);
        (!d.is_empty()).then(|| format!("{mode:?} {fix:?} (1/16 px): {} px, e.g. {:?}", d.len(), d[0]))
    });
}

#[test]
fn polygons_match() {
    polygons(40_000, 3);
}

#[test]
#[ignore = "a million cases; run with --ignored"]
fn polygons_match_million() {
    polygons(MILLION, 13);
}
