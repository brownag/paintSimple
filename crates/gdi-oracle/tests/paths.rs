//! Paths against GDI's own, read back with `GetPath`: flattened curves,
//! the figures GDI builds for each shape, and the outlines it widens them
//! into. These compare vertices exactly, which the pixel tests in
//! `shapes.rs` only sample.

#![cfg(windows)]

mod common;

use common::{MILLION, cases, figures, tidy};
use gdi_oracle::{Canvas, PathOp, Pen, Rng, Shape};
use paint_core::raster::bezier::flatten;
use paint_core::raster::shapes::{self, Path, Pen as P};

/// Random 28.4 cubics from a few pixels to tens of thousands across.
fn curves(n: usize, seed: u64) {
    let mut f = Canvas::new_fix(8, 8);
    f.set_advanced(true);
    cases("flattened curves", seed, n, |rng: &mut Rng| {
        let lim = 16 * [20, 200, 1500, 20000][rng.range(0, 3) as usize];
        let p: Vec<(i32, i32)> = (0..4).map(|_| (rng.range(-lim, lim), rng.range(-lim, lim))).collect();
        let gdi = figures(&f.path(Pen::Solid(1), &Shape::PolyBezier(p.clone()), PathOp::Flatten));
        let mut ours = vec![p[0]];
        flatten([p[0], p[1], p[2], p[3]], |x, y| ours.push((x, y)));
        (gdi != vec![tidy(&ours)]).then(|| format!("{p:?}"))
    });
}

/// A shape in whole pixels, as GDI's call on a canvas whose logical unit
/// is a sixteenth of a pixel (so `GetPath` reports 28.4) and as ours.
fn shape(rng: &mut Rng, widths: (i32, i32)) -> (Shape, Path, Pen) {
    // Large boxes reach corner radii in the tens of thousands of 28.4 units.
    let size = [8, 60, 60, 3000][rng.range(0, 3) as usize];
    let pt = |rng: &mut Rng| (rng.range(-6, size), rng.range(-6, size));
    let (l, t) = pt(rng);
    let (r, b) = pt(rng);
    let poly: Vec<(i32, i32)> = (0..rng.range(2, 6)).map(|_| pt(rng)).collect();
    let bez = [pt(rng), pt(rng), pt(rng), pt(rng)];
    let w = rng.range(widths.0, widths.1);
    let (gpen, pen) = if rng.chance(1, 2) {
        (Pen::Solid(16 * w), P::Solid(w as u32))
    } else {
        (Pen::InsideFrame(16 * w), P::InsideFrame(w as u32))
    };
    let s16 = |v: &[(i32, i32)]| v.iter().map(|&(x, y)| (16 * x, 16 * y)).collect::<Vec<_>>();
    let (cw, ch) = if rng.chance(1, 2) { (16, 16) } else { (rng.range(0, 40), rng.range(0, 40)) };
    let (shape, path) = match rng.range(0, 5) {
        0 => (Shape::Ellipse(16 * l, 16 * t, 16 * r, 16 * b), shapes::ellipse(l, t, r, b, pen)),
        1 => (
            Shape::RoundRect(16 * l, 16 * t, 16 * r, 16 * b, 16 * cw, 16 * ch),
            shapes::round_rect(l, t, r, b, cw, ch, pen),
        ),
        2 => (Shape::Rectangle(16 * l, 16 * t, 16 * r, 16 * b), shapes::rectangle(l, t, r, b, pen)),
        3 => (Shape::Polygon(s16(&poly)), shapes::poly(&poly, true, pen)),
        4 => (Shape::Polyline(s16(&poly)), shapes::poly(&poly, false, pen)),
        _ => (Shape::PolyBezier(s16(&bez)), shapes::bezier(bez, pen)),
    };
    (shape, path, gpen)
}

/// The flattened figures GDI builds for a shape with a cosmetic pen.
fn built(n: usize, seed: u64) {
    let mut f = Canvas::new_fix(8, 8);
    cases("built paths", seed, n, |rng: &mut Rng| {
        let (shape, path, gpen) = shape(rng, (1, 1));
        let gdi = figures(&f.path(gpen, &shape, PathOp::Flatten));
        let ours: Vec<Vec<(i32, i32)>> = path.figures().iter().map(|f| tidy(&f.points)).collect();
        (gdi != ours).then(|| format!("{shape:?} {gpen:?}"))
    });
}

/// Whether `a` is `b` started at another vertex.
fn same_cycle(a: &[(i32, i32)], b: &[(i32, i32)]) -> bool {
    a.len() == b.len() && (a.is_empty() || (0..b.len()).any(|s| (0..a.len()).all(|i| a[i] == b[(s + i) % b.len()])))
}

/// The outlines `WidenPath` makes of a shape with a pen 2 to 6 pixels
/// wide (GDI draws a wide pen by filling exactly this outline).
fn widened(n: usize, seed: u64) {
    let mut f = Canvas::new_fix(8, 8);
    cases("widened outlines", seed, n, |rng: &mut Rng| {
        let (shape, path, gpen) = shape(rng, (2, 6));
        // Rectangles are widened with mitres, and an inside frame pen
        // wider than its box paints the whole figure rather than this
        // outline; the pixel tests in `shapes.rs` pin both.
        let cramped = |l: i32, t: i32, r: i32, b: i32| match gpen {
            Pen::InsideFrame(w) => (r - l).abs() < w || (b - t).abs() < w,
            _ => false,
        };
        let skip = match shape {
            // A rounded rectangle without a corner is a rectangle.
            Shape::Rectangle(..) | Shape::RoundRect(.., 0, _) | Shape::RoundRect(.., 0) => true,
            Shape::Ellipse(l, t, r, b) | Shape::RoundRect(l, t, r, b, ..) => cramped(l, t, r, b),
            _ => false,
        };
        if skip || path.figures().is_empty() {
            return None;
        }
        let gdi = figures(&f.path(gpen, &shape, PathOp::Widen));
        let ours: Vec<Vec<(i32, i32)>> = path.widened(false).unwrap_or_default().iter().map(|c| tidy(c)).collect();
        let same = gdi.len() == ours.len() && gdi.iter().zip(&ours).all(|(a, b)| same_cycle(a, b));
        (!same).then(|| format!("{shape:?} {gpen:?}"))
    });
}

#[test]
fn curves_match() {
    curves(20_000, 5);
}

#[test]
fn built_paths_match() {
    built(20_000, 6);
}

#[test]
fn widened_outlines_match() {
    widened(10_000, 7);
}

#[test]
#[ignore = "a million cases; run with --ignored"]
fn curves_match_million() {
    curves(MILLION, 15);
}

#[test]
#[ignore = "a million cases; run with --ignored"]
fn built_paths_match_million() {
    built(MILLION, 16);
}

#[test]
#[ignore = "a million cases; run with --ignored"]
fn widened_outlines_match_million() {
    widened(MILLION, 17);
}
