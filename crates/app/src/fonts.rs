//! Fonts for the interface and the text tool: the bundled Liberation Sans,
//! the installed fonts, and their glyphs as hinted coverage.
//!
//! The installed fonts are listed on first use only, never at start-up, and
//! nothing here asks for them to draw the bundled font.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use paint_core::editor::east_asian;
use resvg::tiny_skia::{FillRule, Mask, Path, PathBuilder, PathSegment, Point, Transform};
use resvg::usvg::fontdb::{Database, Family, ID, Query, Style, Weight};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, HintingInstance, OutlinePen, SmoothMode, Target};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider};

static REGULAR: &[u8] = include_bytes!("../assets/fonts/LiberationSans-Regular.ttf");
static BOLD: &[u8] = include_bytes!("../assets/fonts/LiberationSans-Bold.ttf");

/// The bundled font's family name.
const BUNDLED: &str = "Liberation Sans";

/// Fonts that other fonts were drawn to match, width for width.
const TWINS: [(&str, &str); 3] =
    [("Arial", BUNDLED), ("Times New Roman", "Liberation Serif"), ("Courier New", "Liberation Mono")];

/// Where East Asian characters are looked for first: Linux's usual family,
/// then those of Windows and macOS.
const EAST_ASIAN: [&str; 7] = [
    "Noto Sans CJK JP",
    "Noto Sans CJK SC",
    "Yu Gothic UI",
    "Microsoft YaHei UI",
    "Malgun Gothic",
    "Hiragino Sans",
    "PingFang SC",
];

/// The largest em in pixels: the text tool's largest size, 4096 points.
const MAX_PX: i32 = 5462;

/// Glyph bitmaps kept by one [`Sized`] before it starts over, in bytes.
const CACHE_BYTES: usize = 16 << 20;

/// A font: its file's data, the face in it, and what has to be imitated.
#[derive(Clone)]
pub struct Face {
    data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    index: u32,
    /// Bold was asked for and this face is not: draw it twice.
    pub fake_bold: bool,
    /// Italic was asked for and this face is upright: slant it.
    pub fake_italic: bool,
}

impl Face {
    fn new(data: impl AsRef<[u8]> + Send + Sync + 'static, index: u32) -> Self {
        Self { data: Arc::new(data), index, fake_bold: false, fake_italic: false }
    }

    /// The whole file, which with [`Face::index`] is what a shaper takes.
    pub fn data(&self) -> &[u8] {
        (*self.data).as_ref()
    }

    pub fn index(&self) -> u32 {
        self.index
    }

    /// The file's own [`Arc`], for a shaper to keep without a copy.
    pub fn shared(&self) -> Arc<dyn AsRef<[u8]> + Send + Sync> {
        self.data.clone()
    }

    /// Whether the face has an outline for `c`.
    pub fn has(&self, c: char) -> bool {
        has_outline(self.data(), self.index, c)
    }

    fn font(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(self.data(), self.index).ok()
    }
}

fn has_outline(data: &[u8], index: u32, c: char) -> bool {
    // A font of colour bitmaps maps the character but has no outline.
    FontRef::from_index(data, index)
        .is_ok_and(|f| f.charmap().map(c).is_some_and(|g| f.outline_glyphs().get(g).is_some()))
}

/// The bundled font.
pub fn bundled(bold: bool) -> Face {
    Face::new(if bold { BOLD } else { REGULAR }, 0)
}

fn database() -> &'static Database {
    static DB: OnceLock<Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = Database::new();
        db.load_system_fonts();
        db
    })
}

/// The installed face `id`, read into memory the first time it is picked.
/// `None` when its file cannot be read or holds no outlines.
fn read(id: ID) -> Option<Face> {
    static READ: LazyLock<Mutex<HashMap<ID, Face>>> = LazyLock::new(Mutex::default);
    let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(face) = read.get(&id) {
        return Some(face.clone());
    }
    let face = database().with_face_data(id, |data, index| {
        let font = FontRef::from_index(data, index).ok()?;
        font.outline_glyphs().format()?;
        Some(Face::new(data.to_vec(), index))
    })??;
    read.insert(id, face.clone());
    Some(face)
}

/// The installed face of `family` nearest to the weight and slant asked for.
fn installed(family: &str, bold: bool, italic: bool) -> Option<Face> {
    let db = database();
    let wanted = family.to_lowercase();
    // The query compares names exactly, so find the name as the font has it.
    let name = db.faces().flat_map(|f| &f.families).find(|f| f.0.to_lowercase() == wanted)?;
    let id = db.query(&Query {
        families: &[Family::Name(&name.0)],
        weight: if bold { Weight::BOLD } else { Weight::NORMAL },
        style: if italic { Style::Italic } else { Style::Normal },
        ..Query::default()
    })?;
    let info = db.face(id)?;
    let mut face = read(id)?;
    face.fake_bold = bold && info.weight.0 < Weight::SEMIBOLD.0;
    face.fake_italic = italic && info.style == Style::Normal;
    Some(face)
}

/// The bundled family. Its italic is not bundled: an installed one is used
/// if there is one.
fn liberation(bold: bool, italic: bool) -> Face {
    if italic && let Some(face) = installed(BUNDLED, bold, true).filter(|f| !f.fake_italic) {
        return face;
    }
    Face { fake_italic: italic, ..bundled(bold) }
}

/// The face for `family`: the installed one, else its metric twin, else the
/// bundled font. [`Face::fake_bold`] and [`Face::fake_italic`] say what the
/// face found leaves to be imitated.
pub fn find(family: &str, bold: bool, italic: bool) -> Face {
    let is = |name: &str| family.eq_ignore_ascii_case(name);
    if is(BUNDLED) {
        return liberation(bold, italic);
    }
    if let Some(face) = installed(family, bold, italic) {
        return face;
    }
    let twin = TWINS.iter().find(|t| is(t.0)).map_or(BUNDLED, |t| t.1);
    if twin != BUNDLED
        && let Some(face) = installed(twin, bold, italic)
    {
        return face;
    }
    liberation(bold, italic)
}

/// The families there are to choose from, sorted without regard to case.
pub fn families() -> &'static [String] {
    static FAMILIES: OnceLock<Vec<String>> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        let installed = database().faces().filter_map(|f| f.families.first().map(|n| n.0.clone()));
        let mut names: Vec<String> = installed.chain([BUNDLED.to_string()]).collect();
        names.sort_by_cached_key(|n| (n.to_lowercase(), n.clone()));
        names.dedup_by_key(|n| n.to_lowercase());
        names
    })
}

/// An installed face that has `c`, the regular one of its family, if any.
/// Every face looked at is only mapped; the one picked is read.
pub fn fallback(c: char) -> Option<Face> {
    static FOUND: LazyLock<Mutex<HashMap<char, Option<ID>>>> = LazyLock::new(Mutex::default);
    let known = FOUND.lock().unwrap_or_else(|e| e.into_inner()).get(&c).copied();
    let id = known.unwrap_or_else(|| {
        let id = search(c);
        FOUND.lock().unwrap_or_else(|e| e.into_inner()).insert(c, id);
        id
    });
    read(id?)
}

fn search(c: char) -> Option<ID> {
    let db = database();
    let preferred: &[&str] = if east_asian(c) { &EAST_ASIAN } else { &[] };
    let mut faces: Vec<_> = db.faces().collect();
    faces.sort_by_cached_key(|f| {
        let name = f.families.first().map_or("", |n| n.0.as_str());
        let rank = preferred.iter().position(|&p| f.families.iter().any(|n| n.0 == p));
        let plain = (f.style != Style::Normal, f.weight.0.abs_diff(Weight::NORMAL.0));
        (rank.unwrap_or(preferred.len()), plain, name.to_lowercase())
    });
    faces.iter().map(|f| f.id).find(|&id| db.with_face_data(id, |data, i| has_outline(data, i, c)) == Some(true))
}

/// A glyph's coverage, 0 to 255, row after row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Glyph {
    /// The first column, from the pen.
    pub left: i32,
    /// The first row, from the baseline, downwards: above it is negative.
    pub top: i32,
    pub w: i32,
    pub h: i32,
    pub coverage: Vec<u8>,
}

impl Glyph {
    /// The glyph lying on its back: a quarter anticlockwise about the pen.
    pub fn turned(&self) -> Glyph {
        let (w, h) = (self.w as usize, self.h as usize);
        let coverage = (0..w).rev().flat_map(|x| (0..h).map(move |y| self.coverage[y * w + x])).collect();
        Glyph { left: self.top, top: -(self.left + self.w), w: self.h, h: self.w, coverage }
    }

    /// Itself over itself one pixel to the right, as GDI imitates bold.
    fn emboldened(self) -> Glyph {
        if self.w == 0 {
            return self;
        }
        let w = self.w as usize;
        let mut coverage = Vec::with_capacity((w + 1) * self.h as usize);
        for row in self.coverage.chunks_exact(w) {
            coverage.extend((0..=w).map(|x| {
                let here = row.get(x).copied().unwrap_or(0);
                here.max(if x == 0 { 0 } else { row[x - 1] })
            }));
        }
        Glyph { w: self.w + 1, coverage, ..self }
    }
}

/// An outline as a `tiny_skia` path: y turned downwards, and slanted for an
/// imitated italic.
struct Pen {
    path: PathBuilder,
    shear: f32,
}

impl Pen {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (x + y * self.shear, -y)
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.line_to(x, y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let ((cx, cy), (x, y)) = (self.at(cx, cy), self.at(x, y));
        self.path.quad_to(cx, cy, x, y);
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let ((ax, ay), (bx, by), (x, y)) = (self.at(ax, ay), self.at(bx, by), self.at(x, y));
        self.path.cubic_to(ax, ay, bx, by, x, y);
    }

    fn close(&mut self) {
        self.path.close();
    }
}

/// A face at a size in pixels to the em, with what has been drawn so far.
pub struct Sized {
    /// From the top of the line to the baseline.
    pub ascent: i32,
    /// From the baseline to the bottom of the line.
    pub descent: i32,
    /// The line's height, GDI's cell.
    pub line: i32,
    face: Face,
    px: i32,
    antialias: bool,
    /// `None` when the font's hints cannot be run: its outlines are then
    /// taken as they are.
    hinting: Option<HintingInstance>,
    advances: HashMap<u32, i32>,
    glyphs: HashMap<u32, Glyph>,
    bytes: usize,
}

impl Sized {
    /// `face` at `px` pixels to the em, its glyphs aliased or grey. A face
    /// that does not parse gives the bundled font.
    pub fn new(face: &Face, px: i32, antialias: bool) -> Self {
        let face = if face.font().is_some() { face.clone() } else { bundled(false) };
        let px = px.clamp(1, MAX_PX);
        let (mut ascent, mut descent, mut hinting) = (px, 0, None);
        if let Some(font) = face.font() {
            let size = Size::new(px as f32);
            let metrics = font.metrics(size, LocationRef::default());
            let scale = px as f32 / f32::from(metrics.units_per_em.max(1));
            let (a, d) = match font.os2() {
                Ok(os2) => (f32::from(os2.us_win_ascent()) * scale, f32::from(os2.us_win_descent()) * scale),
                Err(_) => (metrics.ascent, -metrics.descent),
            };
            let bounded = |v: f32| (v.round() as i32).clamp(0, 4 * px);
            (ascent, descent) = (bounded(a), bounded(d));
            let target = if antialias { Target::from(SmoothMode::Normal) } else { Target::Mono };
            hinting = HintingInstance::new(&font.outline_glyphs(), size, LocationRef::default(), target).ok();
        }
        Self {
            ascent,
            descent,
            line: (ascent + descent).max(1),
            face,
            px,
            antialias,
            hinting,
            advances: HashMap::new(),
            glyphs: HashMap::new(),
            bytes: 0,
        }
    }

    /// The glyph for `c`; 0, the face's box for a missing one, if it has none.
    pub fn glyph_id(&self, c: char) -> u32 {
        self.face.font().and_then(|f| f.charmap().map(c)).map_or(0, |g| g.to_u32())
    }

    /// How far `c` moves the pen, in pixels.
    pub fn advance(&mut self, c: char) -> i32 {
        self.advance_id(self.glyph_id(c))
    }

    pub fn advance_id(&mut self, id: u32) -> i32 {
        if let Some(&a) = self.advances.get(&id) {
            return a;
        }
        let (_, hinted) = self.outline(id);
        let unhinted = || {
            let font = self.face.font()?;
            font.glyph_metrics(Size::new(self.px as f32), LocationRef::default()).advance_width(GlyphId::new(id))
        };
        let a = hinted.or_else(unhinted).map_or(0, |a| (a.round() as i32).clamp(0, 4 * self.px))
            + i32::from(self.face.fake_bold);
        self.advances.insert(id, a);
        a
    }

    pub fn glyph(&mut self, c: char) -> &Glyph {
        self.glyph_by_id(self.glyph_id(c))
    }

    /// A glyph by its number in the font, as a shaper names it.
    pub fn glyph_by_id(&mut self, id: u32) -> &Glyph {
        if !self.glyphs.contains_key(&id) {
            let glyph = self.outline(id).0.and_then(|path| self.fill(&path)).unwrap_or_default();
            let glyph = if self.face.fake_bold { glyph.emboldened() } else { glyph };
            if self.bytes > CACHE_BYTES {
                self.glyphs.clear();
                self.bytes = 0;
            }
            self.bytes += glyph.coverage.len();
            self.glyphs.insert(id, glyph);
        }
        &self.glyphs[&id]
    }

    /// Where an underline goes: its top, in pixels below the baseline, and
    /// its thickness, as the font's `post` table has them.
    pub fn underline(&self) -> (i32, i32) {
        let line =
            self.face.font().and_then(|f| f.metrics(Size::new(self.px as f32), LocationRef::default()).underline);
        let (top, thickness) = line.map_or((self.px as f32 / 10.0, 0.0), |u| (-u.offset, u.thickness));
        ((top.round() as i32).clamp(0, self.px), (thickness.round() as i32).clamp(1, self.px))
    }

    /// A glyph's path, and its advance when hinting gives one.
    fn outline(&self, id: u32) -> (Option<Path>, Option<f32>) {
        let mut pen = Pen { path: PathBuilder::new(), shear: if self.face.fake_italic { 0.2 } else { 0.0 } };
        let Some(font) = self.face.font() else { return (None, None) };
        let Some(glyph) = font.outline_glyphs().get(GlyphId::new(id)) else { return (None, None) };
        let settings = match &self.hinting {
            Some(h) => DrawSettings::hinted(h, false),
            None => DrawSettings::unhinted(Size::new(self.px as f32), LocationRef::default()),
        };
        match glyph.draw(settings, &mut pen) {
            Ok(metrics) => (pen.path.finish(), metrics.advance_width.filter(|_| self.hinting.is_some())),
            Err(_) => (None, None),
        }
    }

    /// `path`'s coverage. `None` for one with no area, or far larger than the
    /// em, as only a damaged font's is.
    fn fill(&self, path: &Path) -> Option<Glyph> {
        let bounds = path.bounds();
        let (left, top) = (bounds.left().floor(), bounds.top().floor());
        let (w, h) = (bounds.right().ceil() - left, bounds.bottom().ceil() - top);
        let limit = (4 * self.px + 16).min(8192) as f32;
        if !(w >= 1.0 && h >= 1.0 && w <= limit && h <= limit && left.abs() <= limit && top.abs() <= limit) {
            return None;
        }
        let coverage = if self.antialias {
            let mut mask = Mask::new(w as u32, h as u32)?;
            mask.fill_path(path, FillRule::Winding, true, Transform::from_translate(-left, -top));
            mask.data().to_vec()
        } else {
            aliased(path, left, top, w as usize, h as usize)
        };
        Some(Glyph { left: left as i32, top: top as i32, w: w as i32, h: h as i32, coverage })
    }
}

/// `path`'s straight edges, its curves cut into pieces far shorter than a pixel,
/// with `(left, top)` moved to the origin.
fn edges(path: &Path, left: f32, top: f32) -> Vec<[(f32, f32); 2]> {
    let mut edges = Vec::new();
    let (mut start, mut at) = ((0.0, 0.0), (0.0, 0.0));
    let moved = |p: Point| (p.x - left, p.y - top);
    let length = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() + (a.1 - b.1).abs();
    let mut curve = |at: &mut (f32, f32), points: &[(f32, f32)]| {
        let from = *at;
        let size = points.iter().fold((0.0, from), |(sum, a), &b| (sum + length(a, b), b)).0;
        let steps = ((size * 32.0).ceil() as usize).clamp(1, 256);
        for i in 1..=steps {
            // De Casteljau, which does for lines, quadratics and cubics.
            let t = i as f32 / steps as f32;
            let (mut p, n) = ([from; 4], points.len());
            p[1..=n].copy_from_slice(points);
            for k in (1..=n).rev() {
                for j in 0..k {
                    p[j] = (p[j].0 + (p[j + 1].0 - p[j].0) * t, p[j].1 + (p[j + 1].1 - p[j].1) * t);
                }
            }
            edges.push([*at, p[0]]);
            *at = p[0];
        }
    };
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                curve(&mut at, &[start]);
                (start, at) = (moved(p), moved(p));
            }
            PathSegment::LineTo(p) => curve(&mut at, &[moved(p)]),
            PathSegment::QuadTo(a, p) => curve(&mut at, &[moved(a), moved(p)]),
            PathSegment::CubicTo(a, b, p) => curve(&mut at, &[moved(a), moved(b), moved(p)]),
            PathSegment::Close => curve(&mut at, &[start]),
        }
    }
    curve(&mut at, &[start]);
    edges
}

/// The stretches of the line at `centre` that are inside, by nonzero winding:
/// of a row, or with `column` of a column.
fn spans(edges: &[[(f32, f32); 2]], centre: f32, column: bool) -> Vec<(f32, f32)> {
    let mut crossings = Vec::new();
    for &[a, b] in edges {
        let ((u0, v0), (u1, v1)) = if column { ((a.1, a.0), (b.1, b.0)) } else { (a, b) };
        if (v0 <= centre) != (v1 <= centre) {
            crossings.push((u0 + (centre - v0) / (v1 - v0) * (u1 - u0), if v1 > v0 { 1 } else { -1 }));
        }
    }
    crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut spans, mut winding, mut from) = (Vec::new(), 0, 0.0);
    for (u, direction) in crossings {
        if winding == 0 {
            from = u;
        }
        winding += direction;
        if winding == 0 {
            spans.push((from, u));
        }
    }
    spans
}

/// Aliased coverage as a monochrome font rasteriser makes it: the pixels
/// whose centres are inside, and one for a stroke that passes between two
/// centres. `tiny_skia` has no such dropout control, and hinted stems and
/// bowls lose pixels without it. A stroke that only ends between two centres
/// (a stub) is left out, as FreeType and GDI leave it.
fn aliased(path: &Path, left: f32, top: f32, w: usize, h: usize) -> Vec<u8> {
    let edges = edges(path, left, top);
    let mut out = vec![0; w * h];
    // Along the rows, then along the columns for the dropouts of level
    // strokes.
    for column in [false, true] {
        let (lines, len) = if column { (w, h) } else { (h, w) };
        let pixel = |line: usize, i: usize| if column { i * w + line } else { line * w + i };
        for line in 0..lines {
            let centre = line as f32 + 0.5;
            for (from, to) in spans(&edges, centre, column) {
                let first = (from - 0.5).ceil().max(0.0) as usize;
                let end = ((to - 0.5).floor() + 1.0).clamp(0.0, len as f32) as usize;
                if first < end {
                    if !column {
                        out[pixel(line, first)..pixel(line, end - 1) + 1].fill(255);
                    }
                    continue;
                }
                let beside = [first.checked_sub(1), Some(first)];
                let inked = beside.into_iter().flatten().any(|i| i < len && out[pixel(line, i)] != 0);
                // It goes on if it is still there nearly half a pixel to
                // either side.
                let goes_on =
                    |by: f32| spans(&edges, centre + by, column).iter().any(|s| s.0 <= to + 1.0 && s.1 >= from - 1.0);
                if !inked && goes_on(-0.49) && goes_on(0.49) {
                    let nearest = ((from + to) / 2.0 - 1.0).ceil().max(0.0) as usize;
                    out[pixel(line, nearest.min(len - 1))] = 255;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The glyph's ink as rows of `#` and `.`, without empty rows around it.
    fn picture(g: &Glyph) -> Vec<String> {
        let row = |r: &[u8]| r.iter().map(|&v| if v >= 128 { '#' } else { '.' }).collect::<String>();
        let mut rows: Vec<String> = g.coverage.chunks(g.w.max(1) as usize).map(row).collect();
        while rows.last().is_some_and(|r| !r.contains('#')) {
            rows.pop();
        }
        while rows.first().is_some_and(|r| !r.contains('#')) {
            rows.remove(0);
        }
        rows
    }

    fn sized(px: i32, antialias: bool) -> Sized {
        Sized::new(&bundled(false), px, antialias)
    }

    #[test]
    fn metrics_and_advances() {
        for (px, ascent, descent) in [(11, 10, 2), (16, 14, 3), (32, 29, 7)] {
            let s = sized(px, false);
            assert_eq!((s.ascent, s.descent, s.line), (ascent, descent, ascent + descent), "{px} px");
        }
        let mut s = sized(11, false);
        assert_eq!(['A', 'g', ' ', 'i'].map(|c| s.advance(c)), [8, 6, 3, 2]);
        assert_eq!(sized(32, false).underline(), (1, 2));
    }

    #[test]
    fn reference_pictures() {
        let mut s = sized(11, false);
        let a = ["...##...", "...##...", "..#..#..", "..#..#..", "..#..##.", ".######.", ".#....#.", "#......#"];
        let g = [".####.", ".#..#.", "#...#.", "#...#.", ".#..#.", ".####.", "....#.", ".####."];
        assert_eq!(picture(s.glyph('A')), a);
        assert_eq!((s.glyph('A').left, s.glyph('A').top), (0, -8));
        assert_eq!(picture(s.glyph('g')), g);
        // The quotation mark's strokes are thinner than a pixel: dropout
        // control keeps them.
        assert_eq!(picture(s.glyph('"')).len(), 3);
    }

    #[test]
    fn aliased_or_grey() {
        for c in "Agmo@".chars() {
            assert!(sized(11, false).glyph(c).coverage.iter().all(|&v| v == 0 || v == 255), "{c}");
        }
        assert!(sized(11, true).glyph('A').coverage.iter().any(|&v| v > 0 && v < 255));
    }

    #[test]
    fn substitutes_and_missing_characters() {
        let unknown = find("No Such Font 7f3a", true, false);
        assert!(unknown.data() == BOLD && !unknown.fake_bold && !unknown.fake_italic);
        assert!(find("liberation sans", false, false).data() == REGULAR);
        assert!(families().iter().any(|f| f == BUNDLED));
        assert!(families().windows(2).all(|p| p[0].to_lowercase() < p[1].to_lowercase()));
        let mut s = sized(16, false);
        assert!(!bundled(false).has('\u{E000}'));
        assert_eq!(s.glyph_id('\u{E000}'), 0);
        assert!(s.glyph('\u{E000}').coverage.contains(&255), "the .notdef box");
        // No machine has a font for a noncharacter.
        assert!(fallback('\u{10FFFF}').is_none());
    }

    #[test]
    fn installed_fonts() {
        let Some(face) = fallback('中') else {
            println!("skipped: no installed font has U+4E2D");
            return;
        };
        assert!(face.has('中'));
        let family = families().iter().find(|f| f.as_str() == "Noto Sans CJK JP");
        let Some(family) = family else {
            println!("skipped: Noto Sans CJK JP is not installed");
            return;
        };
        // Preferred over every other face with the character, and found by
        // name in any case.
        assert!(find(&family.to_uppercase(), false, false).data() == face.data());
        let slanted = find(family, true, true);
        assert!(!slanted.fake_bold && slanted.fake_italic);
    }

    #[test]
    fn imitations_and_turning() {
        let plain = sized(16, false).glyph('l').clone();
        let mut bold = Sized::new(&Face { fake_bold: true, ..bundled(false) }, 16, false);
        assert_eq!(bold.advance('l'), sized(16, false).advance('l') + 1);
        assert_eq!(bold.glyph('l').w, plain.w + 1);
        let mut italic = Sized::new(&Face { fake_italic: true, ..bundled(false) }, 16, false);
        assert!(italic.glyph('l').w > plain.w);

        let g = Glyph { left: 1, top: -2, w: 3, h: 2, coverage: vec![1, 2, 3, 4, 5, 6] };
        assert_eq!(g.turned(), Glyph { left: -2, top: -4, w: 2, h: 3, coverage: vec![3, 6, 2, 5, 1, 4] });
    }

    #[test]
    fn damaged_fonts_do_not_panic() {
        fn send<T: Send>() {}
        send::<Sized>();
        let cut = Face::new(REGULAR[..3000].to_vec(), 0);
        let mut flipped = REGULAR.to_vec();
        flipped.iter_mut().skip(1000).step_by(97).for_each(|b| *b = !*b);
        for face in [Face::new(vec![1, 2, 3], 9), cut, Face::new(flipped, 0)] {
            for px in [0, 11, i32::MAX] {
                let mut s = Sized::new(&face, px, true);
                s.underline();
                for c in "Ag".chars() {
                    s.advance(c);
                    if px == 11 {
                        s.glyph(c);
                    }
                }
            }
        }
    }
}
