//! Shapes drawn by GDI against `paint_core::raster::shapes`, pixel for
//! pixel: every kind, with no pen, cosmetic and wide solid pens and
//! inside frame pens, with and without a brush.

#![cfg(windows)]

mod common;

use common::{MILLION, cases};
use gdi_oracle::{Canvas, FillMode, Pen, Rng, Shape};
use paint_core::raster::polygon::FillRule;
use paint_core::raster::shapes::{self, Path, Pen as P};
use paint_core::{Mask, Rect};

const SIZE: i32 = 64;

/// A box corner: mostly near the canvas, some far off it; the second
/// corner sometimes repeats a coordinate of the first, or sits one pixel
/// from it, for empty and one-pixel boxes.
fn corners(rng: &mut Rng) -> (i32, i32, i32, i32) {
    let reach = match rng.range(0, 7) {
        0 => 6,
        1 => 600,
        _ => SIZE + 6,
    };
    let mut c = || rng.range(-6, reach);
    let (l, t, mut r, mut b) = (c(), c(), c(), c());
    match rng.range(0, 7) {
        0 => r = l,
        1 => b = t,
        2 => r = l + 1,
        3 => b = t - 1,
        _ => {}
    }
    (l, t, r, b)
}

/// A random shape both ways, its GDI pen and ours, and whether a brush
/// fills it.
fn shape(rng: &mut Rng) -> (Shape, Path, Pen, bool) {
    let width = rng.range(1, 6);
    let (gpen, pen) = match rng.range(0, 4) {
        0 => (Pen::Null, P::Null),
        1 | 2 => (Pen::Solid(width), P::Solid(width as u32)),
        _ => (Pen::InsideFrame(width), P::InsideFrame(width as u32)),
    };
    let (l, t, r, b) = corners(rng);
    let pt = |rng: &mut Rng| {
        let reach = SIZE + 6;
        (rng.range(-6, reach), rng.range(-6, reach))
    };
    let kind = rng.range(0, 5);
    let (shape, path) = match kind {
        0 => (Shape::Ellipse(l, t, r, b), shapes::ellipse(l, t, r, b, pen)),
        1 => {
            // Classic Paint's corner is 16 by 16; other sizes test the
            // corner scaling.
            let (cw, ch) = if rng.chance(1, 2) { (16, 16) } else { (rng.range(0, 40), rng.range(0, 40)) };
            (Shape::RoundRect(l, t, r, b, cw, ch), shapes::round_rect(l, t, r, b, cw, ch, pen))
        }
        2 => (Shape::Rectangle(l, t, r, b), shapes::rectangle(l, t, r, b, pen)),
        3 => {
            let n = rng.range(2, 7) as usize;
            let pts: Vec<(i32, i32)> = (0..n).map(|_| pt(rng)).collect();
            (Shape::Polygon(pts.clone()), shapes::poly(&pts, true, pen))
        }
        4 => {
            let n = rng.range(2, 7) as usize;
            let pts: Vec<(i32, i32)> = (0..n).map(|_| pt(rng)).collect();
            (Shape::Polyline(pts.clone()), shapes::poly(&pts, false, pen))
        }
        _ => {
            let p = [pt(rng), pt(rng), pt(rng), pt(rng)];
            (Shape::PolyBezier(p.to_vec()), shapes::bezier(p, pen))
        }
    };
    // Lines and curves are never filled, and a filled shape needs no pen.
    let open = kind >= 4;
    let brush = !open && (gpen == Pen::Null || rng.chance(1, 2));
    let gpen = if open && gpen == Pen::Null { Pen::Solid(1) } else { gpen };
    let path = if open && pen == P::Null { rebuild(&shape) } else { path };
    (shape, path, gpen, brush)
}

/// An open shape drawn with a one-pixel pen in place of no pen.
fn rebuild(shape: &Shape) -> Path {
    match shape {
        Shape::Polyline(p) => shapes::poly(p, false, P::Solid(1)),
        Shape::PolyBezier(p) => shapes::bezier([p[0], p[1], p[2], p[3]], P::Solid(1)),
        _ => unreachable!(),
    }
}

fn draw(n: usize, seed: u64) {
    let mut c = Canvas::new(SIZE, SIZE);
    let clip = Rect::new(0, 0, SIZE, SIZE);
    cases("shapes", seed, n, |rng: &mut Rng| {
        let (shape, path, gpen, brush) = shape(rng);
        let g = c.draw(gpen, brush.then_some(FillMode::Alternate), &shape);
        let mut m = Mask::new(clip);
        if brush {
            path.fill(FillRule::EvenOdd, clip, &mut m);
        }
        path.stroke(brush, clip, &mut m);
        let d = g.diff(&m);
        (!d.is_empty()).then(|| format!("{shape:?} {gpen:?} brush {brush}: {} px, e.g. {:?}", d.len(), d[0]))
    });
}

#[test]
fn shapes_match() {
    draw(40_000, 4);
}

#[test]
#[ignore = "a million cases; run with --ignored"]
fn shapes_match_million() {
    draw(MILLION, 14);
}
