//! GDI as the reference rasteriser: draws primitives through GDI into a
//! 32-bit DIB section and reads back which pixels it covered, as a
//! `paint_core::Mask`, so tests can compare paint-core's rasterisers with
//! classic Paint's drawing library pixel for pixel.
//!
//! Everything is drawn in black on white; a pixel counts as covered when
//! its colour bytes are no longer white. GDI zeroes the alpha byte of the
//! pixels it writes, so only the colour bytes are compared.

#![cfg(windows)]

use paint_core::{Mask, Rect};
use windows::Win32::Foundation::{COLORREF, POINT};
use windows::Win32::Graphics::Gdi::{
    ALTERNATE, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, BS_SOLID, BeginPath, CREATE_POLYGON_RGN_MODE,
    CreateCompatibleDC, CreateDIBSection, CreatePen, DIB_RGB_COLORS, DeleteDC, DeleteObject, Ellipse, EndPath,
    ExtCreatePen, FlattenPath, GM_ADVANCED, GM_COMPATIBLE, GdiFlush, GetPath, GetStockObject, HBITMAP, HDC, HGDIOBJ,
    LOGBRUSH, LineTo, MM_ANISOTROPIC, MM_TEXT, MoveToEx, NULL_BRUSH, NULL_PEN, PEN_STYLE, PS_ENDCAP_FLAT,
    PS_ENDCAP_ROUND, PS_ENDCAP_SQUARE, PS_GEOMETRIC, PS_INSIDEFRAME, PS_JOIN_BEVEL, PS_JOIN_MITER, PS_JOIN_ROUND,
    PS_SOLID, PolyBezier, Polygon, Polyline, Rectangle, RoundRect, SelectObject, SetGraphicsMode, SetMapMode,
    SetPolyFillMode, SetViewportExtEx, SetWindowExtEx, WINDING, WidenPath,
};

const WHITE: u32 = 0x00FF_FFFF;
const BLACK: COLORREF = COLORREF(0);

/// The pen a shape is outlined with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pen {
    /// `NULL_PEN`: no outline.
    Null,
    /// `CreatePen(PS_SOLID, width, ..)`: cosmetic at width 0 and 1, a
    /// geometric pen with round caps and joins above that.
    Solid(i32),
    /// `CreatePen(PS_INSIDEFRAME, width, ..)`: as `Solid`, but shapes
    /// drawn in a bounding box shrink so the pen stays inside it.
    InsideFrame(i32),
    /// `ExtCreatePen(PS_GEOMETRIC | PS_SOLID | cap | join, width, ..)`.
    Geometric { width: u32, cap: Cap, join: Join },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    Round,
    Square,
    Flat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    Round,
    Bevel,
    Miter,
}

/// Fill rule for `Polygon`, as `SetPolyFillMode` takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillMode {
    Alternate,
    Winding,
}

/// A GDI drawing call. Coordinates are logical units: whole pixels on a
/// `Canvas::new` canvas, sixteenths of a pixel on a `Canvas::new_fix` one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    /// `MoveToEx(x0, y0)` then `LineTo(x1, y1)`.
    LineTo(i32, i32, i32, i32),
    Polyline(Vec<(i32, i32)>),
    Polygon(Vec<(i32, i32)>),
    /// `PolyBezier` with 3n + 1 points.
    PolyBezier(Vec<(i32, i32)>),
    Rectangle(i32, i32, i32, i32),
    Ellipse(i32, i32, i32, i32),
    /// Box, then the corner ellipse's width and height.
    RoundRect(i32, i32, i32, i32, i32, i32),
}

/// A segment type of a path read back with `GetPath`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vertex {
    MoveTo(i32, i32),
    LineTo(i32, i32),
    BezierTo(i32, i32),
    /// The same as `LineTo`, and the figure closes after it.
    LineToClose(i32, i32),
    BezierToClose(i32, i32),
}

/// A white 32-bit top-down DIB section selected into a memory DC.
pub struct Canvas {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Canvas {
    /// A `w` x `h` canvas in `MM_TEXT`: one logical unit per pixel.
    pub fn new(w: i32, h: i32) -> Self {
        assert!(w > 0 && h > 0);
        // SAFETY: a memory DC compatible with the screen, deleted in drop.
        let dc = unsafe { CreateCompatibleDC(None) };
        assert!(!dc.is_invalid(), "CreateCompatibleDC failed");
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: bmi describes a w x h 32-bit DIB; `bits` receives its
        // pixel pointer, valid until the bitmap is deleted in drop.
        let bmp = unsafe { CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
            .expect("CreateDIBSection failed");
        // SAFETY: both handles are live; drop restores `old` before
        // deleting the bitmap.
        let old = unsafe { SelectObject(dc, bmp.into()) };
        let mut c = Self { dc, bmp, old, bits: bits.cast(), w, h };
        c.clear();
        c
    }

    /// A canvas whose logical units are sixteenths of a pixel
    /// (`MM_ANISOTROPIC`, window extent 16, viewport extent 1), so shapes
    /// can be placed at the 28.4 fixed-point device positions GDI keeps
    /// internally, and `path` reads those positions back exactly.
    pub fn new_fix(w: i32, h: i32) -> Self {
        let c = Self::new(w, h);
        // SAFETY: the DC is live; mapping-mode calls only change its state.
        unsafe {
            SetMapMode(c.dc, MM_ANISOTROPIC);
            let _ = SetWindowExtEx(c.dc, 16, 16, None);
            let _ = SetViewportExtEx(c.dc, 1, 1, None);
        }
        c
    }

    pub fn width(&self) -> i32 {
        self.w
    }

    pub fn height(&self) -> i32 {
        self.h
    }

    /// Paints the whole canvas white.
    pub fn clear(&mut self) {
        self.pixels_mut().fill(WHITE);
    }

    /// The pixels GDI changed since the last `clear`.
    pub fn mask(&self) -> Mask {
        let mut m = Mask::new(Rect::new(0, 0, self.w, self.h));
        for (y, row) in self.pixels().chunks_exact(self.w as usize).enumerate() {
            for (x, &p) in row.iter().enumerate() {
                if p & 0x00FF_FFFF != WHITE {
                    m.set(x as i32, y as i32);
                }
            }
        }
        m
    }

    /// Clears, draws `shape` with `pen` and (for closed shapes) a solid
    /// black brush or none, and returns the covered pixels.
    pub fn draw(&mut self, pen: Pen, fill: Option<FillMode>, shape: &Shape) -> Mask {
        self.clear();
        self.draw_over(pen, fill, shape);
        self.mask()
    }

    /// Draws without clearing first.
    pub fn draw_over(&mut self, pen: Pen, fill: Option<FillMode>, shape: &Shape) {
        let dc = self.dc;
        let hpen = make_pen(pen);
        // SAFETY: stock brushes need no deletion; the pen made here is
        // deselected and deleted below, after the drawing call.
        unsafe {
            let brush = GetStockObject(if fill.is_some() { BLACK_BRUSH } else { NULL_BRUSH });
            let old_brush = SelectObject(dc, brush);
            let old_pen = SelectObject(dc, hpen.0);
            SetPolyFillMode(dc, poly_mode(fill.unwrap_or(FillMode::Alternate)));
            call_shape(dc, shape);
            SelectObject(dc, old_pen);
            SelectObject(dc, old_brush);
            if hpen.1 {
                let _ = DeleteObject(hpen.0);
            }
            let _ = GdiFlush();
        }
    }

    /// The path GDI builds for `shape` (`BeginPath`, the call,
    /// `EndPath`), optionally flattened or widened with `pen` first, read
    /// back with `GetPath`. On a `new_fix` canvas the points are in 28.4
    /// fixed point, i.e. exactly as GDI stores them.
    pub fn path(&mut self, pen: Pen, shape: &Shape, op: PathOp) -> Vec<Vertex> {
        let dc = self.dc;
        let hpen = make_pen(pen);
        let mut out = Vec::new();
        // SAFETY: the DC is live; GetPath writes at most `n` points and
        // types into buffers of that length.
        unsafe {
            let old_pen = SelectObject(dc, hpen.0);
            let _ = BeginPath(dc);
            call_shape(dc, shape);
            let _ = EndPath(dc);
            match op {
                PathOp::AsBuilt => {}
                PathOp::Flatten => {
                    let _ = FlattenPath(dc);
                }
                PathOp::Widen => {
                    let _ = WidenPath(dc);
                }
            }
            let n = GetPath(dc, None, None, 0);
            if n > 0 {
                let mut pts = vec![POINT::default(); n as usize];
                let mut types = vec![0u8; n as usize];
                let got = GetPath(dc, Some(pts.as_mut_ptr()), Some(types.as_mut_ptr()), n);
                for i in 0..got.max(0) as usize {
                    let (x, y) = (pts[i].x, pts[i].y);
                    let t = types[i];
                    let close = t & 1 != 0;
                    out.push(match t & !1 {
                        6 => Vertex::MoveTo(x, y),
                        2 if close => Vertex::LineToClose(x, y),
                        2 => Vertex::LineTo(x, y),
                        4 if close => Vertex::BezierToClose(x, y),
                        4 => Vertex::BezierTo(x, y),
                        other => panic!("unknown path point type {other}"),
                    });
                }
            }
            // Discard the path if GetPath left one (it does not consume it).
            let _ = BeginPath(dc);
            let _ = EndPath(dc);
            SelectObject(dc, old_pen);
            if hpen.1 {
                let _ = DeleteObject(hpen.0);
            }
        }
        out
    }

    /// Back to one logical unit per pixel.
    pub fn reset_mapping(&mut self) {
        // SAFETY: the DC is live.
        unsafe {
            SetMapMode(self.dc, MM_TEXT);
        }
    }

    /// Switches between `GM_COMPATIBLE` (the default, which rounds
    /// polygon and Bézier points to whole pixels) and `GM_ADVANCED`
    /// (which keeps them in 28.4 fixed point).
    pub fn set_advanced(&mut self, on: bool) {
        // SAFETY: the DC is live.
        unsafe {
            SetGraphicsMode(self.dc, if on { GM_ADVANCED } else { GM_COMPATIBLE });
        }
    }

    fn pixels(&self) -> &[u32] {
        // SAFETY: `bits` points at w * h u32 pixels owned by the DIB
        // section, alive as long as `self`; GDI writes to it only during
        // the drawing calls, which take `&mut self` and flush.
        unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h) as usize) }
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        // SAFETY: as in `pixels`; `&mut self` makes this the only view.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }
}

/// What `Canvas::path` does to the path before reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathOp {
    AsBuilt,
    Flatten,
    Widen,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: restores the DC's original bitmap, then deletes the
        // bitmap and the DC this struct created.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn poly_mode(m: FillMode) -> CREATE_POLYGON_RGN_MODE {
    match m {
        FillMode::Alternate => ALTERNATE,
        FillMode::Winding => WINDING,
    }
}

/// The pen object and whether it must be deleted (stock objects must not).
fn make_pen(pen: Pen) -> (HGDIOBJ, bool) {
    // SAFETY: plain object-creation calls; the caller deletes the result.
    unsafe {
        match pen {
            Pen::Null => (GetStockObject(NULL_PEN), false),
            Pen::Solid(w) => (CreatePen(PS_SOLID, w, BLACK).into(), true),
            Pen::InsideFrame(w) => (CreatePen(PS_INSIDEFRAME, w, BLACK).into(), true),
            Pen::Geometric { width, cap, join } => {
                let cap = match cap {
                    Cap::Round => PS_ENDCAP_ROUND,
                    Cap::Square => PS_ENDCAP_SQUARE,
                    Cap::Flat => PS_ENDCAP_FLAT,
                };
                let join = match join {
                    Join::Round => PS_JOIN_ROUND,
                    Join::Bevel => PS_JOIN_BEVEL,
                    Join::Miter => PS_JOIN_MITER,
                };
                let lb = LOGBRUSH { lbStyle: BS_SOLID, lbColor: BLACK, lbHatch: 0 };
                let style = PEN_STYLE(PS_GEOMETRIC.0 | PS_SOLID.0 | cap.0 | join.0);
                (ExtCreatePen(style, width, &lb, None).into(), true)
            }
        }
    }
}

fn pts(v: &[(i32, i32)]) -> Vec<POINT> {
    v.iter().map(|&(x, y)| POINT { x, y }).collect()
}

/// # Safety
/// `dc` must be a live device context.
unsafe fn call_shape(dc: HDC, shape: &Shape) {
    // SAFETY: the caller guarantees `dc`; the point slices outlive the calls.
    unsafe {
        match *shape {
            Shape::LineTo(x0, y0, x1, y1) => {
                let _ = MoveToEx(dc, x0, y0, None);
                let _ = LineTo(dc, x1, y1);
            }
            Shape::Polyline(ref v) => {
                let _ = Polyline(dc, &pts(v));
            }
            Shape::Polygon(ref v) => {
                let _ = Polygon(dc, &pts(v));
            }
            Shape::PolyBezier(ref v) => {
                let _ = PolyBezier(dc, &pts(v));
            }
            Shape::Rectangle(l, t, r, b) => {
                let _ = Rectangle(dc, l, t, r, b);
            }
            Shape::Ellipse(l, t, r, b) => {
                let _ = Ellipse(dc, l, t, r, b);
            }
            Shape::RoundRect(l, t, r, b, w, h) => {
                let _ = RoundRect(dc, l, t, r, b, w, h);
            }
        }
    }
}

/// A small xorshift generator for reproducible random test cases.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Uniform in `lo..=hi`.
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        debug_assert!(lo <= hi);
        let span = (hi as i64 - lo as i64 + 1) as u64;
        (lo as i64 + (self.next_u64() % span) as i64) as i32
    }

    pub fn chance(&mut self, num: u32, den: u32) -> bool {
        (self.next_u64() % den as u64) < num as u64
    }
}

/// Formats a mask as rows of `#` and `.` over `bounds`, for failure
/// messages.
pub fn picture(m: &Mask, bounds: Rect) -> String {
    let mut s = String::new();
    for y in bounds.y..bounds.bottom() {
        for x in bounds.x..bounds.right() {
            s.push(if m.get(x, y) { '#' } else { '.' });
        }
        s.push('\n');
    }
    s
}

/// Two masks side by side over `bounds`: `#` both, `G` only the first
/// (GDI), `o` only the second (ours), `.` neither.
pub fn picture_diff(gdi: &Mask, ours: &Mask, bounds: Rect) -> String {
    let mut s = String::new();
    for y in bounds.y..bounds.bottom() {
        for x in bounds.x..bounds.right() {
            s.push(match (gdi.get(x, y), ours.get(x, y)) {
                (true, true) => '#',
                (true, false) => 'G',
                (false, true) => 'o',
                (false, false) => '.',
            });
        }
        s.push('\n');
    }
    s
}
