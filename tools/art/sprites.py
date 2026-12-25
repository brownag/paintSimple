"""paintSimple's own art, the bitmaps the app embeds
(crates/app/assets/MANIFEST.md): each function returns a pixels.Canvas,
and `build` writes them as PNGs laid out as the chrome's source
rectangles expect (crates/app/src/art.rs).

The Classic Dark tool icons are made from the classic ones by
`to_dark`; Occult's are the classic ones recoloured, three subjects
redrawn (a cauldron, a dagger, an eyeball, after jspaint's ideas), and
five of jspaint's own Occult drawings kept as they are (KEEP_OCCULT),
which are MIT with jspaint's code and are read from the jspaint clone
beside this repository.

    py -3 tools/art/sprites.py [OUT_DIR]

OUT_DIR defaults to crates/app/assets/art, the app's own; then run
crates/app/assets/convert.py to write the files the app embeds.
tools/art/page.py builds into tools/art/out/png instead, so a drawing
can be reviewed before it reaches the app.
"""
import math
import os
import random
import sys

from PIL import Image

from pixels import Canvas, dashed, ellipse, line, path, polygon, rect, rod

HERE = os.path.dirname(os.path.abspath(__file__))
APP_ART = os.path.normpath(os.path.join(HERE, "..", "..", "crates", "app", "assets", "art"))
# The jspaint clone (CLAUDE.md), at the commit research/jspaint-map.md maps.
JSPAINT_IMAGES = os.path.normpath(os.path.join(HERE, "..", "..", "..", "jspaint", "images"))

TOOL_NAMES = ["Free-Form Select", "Select", "Eraser/Color Eraser", "Fill With Color", "Pick Color",
              "Magnifier", "Pencil", "Brush", "Airbrush", "Text", "Line", "Curve", "Rectangle",
              "Polygon", "Ellipse", "Rounded Rectangle"]
# jspaint's own Occult drawings, kept: a pentagram, an inverted cross, a
# snake, a star, a brain-like ellipse. Only plain geometry (the ellipse's
# outline) or a few coinciding pixels are shared with the classic icons.
KEEP_OCCULT = {0, 10, 11, 13, 14}


# --- Tool icons, 16 x 16 ---------------------------------------------------

def freeform():
    """A dashed five-pointed star, skewed as CSS's skewY(10deg) does
    about its centre: y + x * tan(10 degrees)."""
    c = Canvas(16, 16)
    t = math.tan(math.radians(10))
    pts = []
    for k in range(10):
        a = math.radians(-90 + 36 * k)
        r = 7.0 if k % 2 == 0 else 2.9
        x, y = r * math.cos(a), r * math.sin(a)
        pts.append((math.floor(7.5 + x + 0.5), math.floor(7.5 + y + x * t + 0.5)))
    c.paint(dashed(path(pts, closed=True), 3, 1, 2), "k")
    return c


def select():
    c = Canvas(16, 16)
    pts = path([(1, 2), (14, 2), (14, 13), (1, 13)], closed=True)
    c.paint(dashed(pts, 2, 2), "k")
    return c


def eraser():
    c = Canvas(16, 16)
    c.grid([
        "................",
        "................",
        "................",
        ".....kkkkkkkkkkk",
        "....kwwwwwkbbbkk",
        "...kwwwwwkbbbknk",
        "..kwwwwwkbbbknnk",
        ".kkkkkkkkkkknnnk",
        ".kgggggkbbbknnk.",
        ".kgggggkbbbknk..",
        ".kgggggkbbbkk...",
        ".kkkkkkkkkkk....",
        "................",
        "................",
        "................",
        "................",
    ])
    return c


def bucket(paint="r", shade="m"):
    c = Canvas(16, 16)
    c.paint(set(path([(3, 6), (3, 3), (5, 1), (10, 1), (12, 3), (12, 6)])), "k")
    body = polygon([(2, 6), (13, 6), (11, 14), (4, 14)])
    c.paint(body, lambda x, y: "w" if x < 6 else ("g" if x < 10 else "d"), outline="k")
    c.paint(ellipse(8, 6.5, 6, 1.8), paint, outline="k")
    c.grid(["...", ".k.", "k" + paint + "k", "k" + paint + "k", ".k."], 12, 9)
    c.set(13, 11, shade)
    return c


def dropper():
    c = Canvas(16, 16)
    mask, col = rod((2.0, 14.0), (13.6, 2.4), [
        (0.10, 0.5, 1.2, "c", "c", "t"),
        (0.60, 1.6, 1.6, "w", "c", "t"),
        (0.70, 2.4, 2.4, "w", "g", "d"),
        (1.00, 2.6, 2.0, "r", "r", "m"),
    ])
    c.paint(mask, col, outline="k")
    c.set(1, 15, "c")
    return c


def magnifier_lens(c, glass):
    lens = ellipse(6.5, 6.5, 5.6, 5.6)
    c.paint(lens, glass, outline="k")
    inner = ellipse(6.5, 6.5, 4.6, 4.6)
    for p in lens - inner:
        if c.get(*p) != "k":
            c.set(*p, "d" if p[0] + p[1] > 12 else "g")


def magnifier():
    c = Canvas(16, 16)
    mask, col = rod((15.2, 15.2), (9.6, 9.6), [(1.0, 1.5, 1.5, "B", "B", "m")])
    c.paint(mask, col, outline="k")
    magnifier_lens(c, lambda x, y: "w" if (x - 4) ** 2 + (y - 4) ** 2 <= 4 else "c")
    return c


def pencil():
    c = Canvas(16, 16)
    mask, col = rod((1.2, 14.8), (14.6, 1.4), [
        (0.10, 0.3, 1.0, "D", "k", "k"),
        (0.26, 1.0, 2.1, "T", "T", "B"),
        (0.80, 2.1, 2.1, "y", "y", "o"),
        (0.88, 2.1, 2.1, "w", "g", "d"),
        (1.00, 2.1, 2.1, "P", "P", "r"),
    ])
    c.paint(mask, col, outline="k")
    return c


def brush(paint="b", shade="n"):
    c = Canvas(16, 16)
    mask, col = rod((5.0, 15.4), (12.4, 0.4), [
        (0.16, 0.5, 2.2, paint, paint, shade),
        (0.40, 2.2, 3.0, "T", "T", "B"),
        (0.52, 2.6, 2.6, "w", "g", "d"),
        (1.00, 1.9, 1.5, "r", "r", "m"),
    ])
    c.paint(mask, col, outline="k")
    return c


def airbrush(can=("r", "R", "m"), spray="r"):
    c = Canvas(16, 16)
    light, mid, dark = can
    c.paint(rect(7, 6, 13, 15), lambda x, y: light if x < 9 else (mid if x < 12 else dark), outline="k")
    c.paint(rect(8, 3, 12, 6), lambda x, y: "w" if x < 10 else "g", outline="k")
    c.paint(rect(6, 4, 8, 5), "k")
    # A fan of dots out of the nozzle, to the left; `s` marks a dot.
    for j, row in enumerate(["s...s.", ".s.s..", "s.s.ss", ".s.ss.", "s.s.ss", ".s.s..", "s...s."]):
        for i, ch in enumerate(row):
            if ch == "s":
                c.set(i, 1 + j, spray)
    return c


def text_a(ink="k"):
    c = Canvas(16, 16)
    c.grid([
        "................",
        "................",
        ".......kk.......",
        "......kkkk......",
        ".....kk..kk.....",
        ".....kk..kk.....",
        "....kk....kk....",
        "....kk....kk....",
        "...kkkkkkkkkk...",
        "...kkkkkkkkkk...",
        "..kk........kk..",
        "..kk........kk..",
        ".kk..........kk.",
        ".kk..........kk.",
        "................",
        "................",
    ])
    return recolour(c, {"k": ink})


def line_tool():
    c = Canvas(16, 16)
    for x, y in line(2, 2, 13, 13):
        c.set(x, y, "k")
        c.set(x + 1, y, "k")
    return c


def curve():
    """The owner's drawing: one S-shaped wave."""
    c = Canvas(16, 16)
    c.grid([
        "..kkkk..........",
        ".kk..kk........k",
        "kk....kk......kk",
        "k......kk....kk.",
        "........kk..kk..",
        ".........kkkk...",
    ], 0, 5)
    return c


def shape(mask):
    c = Canvas(16, 16)
    c.paint(mask, "g", outline="k")
    return c


def ellipse_tool():
    c = Canvas(16, 16)
    c.grid([
        ".....kkkkkk.....",
        "...kkggggggkk...",
        "..kggggggggggk..",
        ".kggggggggggggk.",
        ".kggggggggggggk.",
        ".kggggggggggggk.",
        ".kggggggggggggk.",
        "..kggggggggggk..",
        "...kkggggggkk...",
        ".....kkkkkk.....",
    ], 0, 3)
    return c


def round_rect_tool():
    """A rectangle with each corner cut at 45 degrees, three pixels deep."""
    c = Canvas(16, 16)
    rows = ["...kkkkkkkkkk...", "..kggggggggggk..", ".kggggggggggggk."]
    c.grid(rows + ["kggggggggggggggk"] * 8 + rows[::-1], 0, 1)
    return c


# The Polygon icon is a cat's face: ears, cheeks and chin, eight corners.
TOOLS = [freeform, select, eraser, bucket, dropper, magnifier, pencil, brush, airbrush, text_a, line_tool,
         curve, lambda: shape(rect(1, 3, 14, 12)),
         lambda: shape(polygon([(1, 8), (2, 1), (6, 5), (9, 5), (13, 1), (14, 8), (11, 13), (4, 13)])),
         ellipse_tool, round_rect_tool]


# --- Occult's own subjects -------------------------------------------------

def cauldron():
    c = Canvas(16, 16)
    for x, y in [(4, 2), (7, 0), (10, 1), (8, 3)]:
        c.paint(ellipse(x + 0.5, y + 0.5, 1.1, 1.1), "l", outline="G")
    c.paint(ellipse(8, 9, 6.6, 5), lambda x, y: "D" if x < 6 else "k", outline="k")
    c.paint(ellipse(8, 5.5, 6, 1.6), "l", outline="k")
    for x in (3, 12):
        c.set(x, 14, "k")
    for x, y, f in [(5, 15, "r"), (6, 14, "O"), (7, 15, "y"), (8, 14, "r"), (9, 15, "O"), (10, 15, "r")]:
        c.set(x, y, f)
    return c


def dagger():
    c = Canvas(16, 16)
    mask, col = rod((1.4, 14.6), (14.8, 1.2), [
        (0.60, 0.4, 2.1, "w", "g", "d"),
        (0.67, 3.8, 3.8, "y", "O", "B"),
        (0.92, 1.4, 1.4, "m", "m", "R"),
        (1.00, 2.0, 2.0, "y", "O", "B"),
    ])
    c.paint(mask, col, outline="k")
    for p in [(4, 11), (5, 10), (6, 10), (3, 15), (4, 15), (5, 15), (6, 14)]:
        c.set(*p, "r")
    return c


def eyeball():
    c = Canvas(16, 16)
    mask, col = rod((15.2, 15.2), (9.6, 9.6), [(1.0, 1.5, 1.5, "B", "B", "m")])
    c.paint(mask, col, outline="k")
    magnifier_lens(c, "w")
    c.paint(ellipse(6.5, 6.5, 2.6, 2.6), "b", outline="n")
    c.paint(ellipse(6.5, 6.5, 1.1, 1.1), "k")
    for p in [(3, 9), (2, 8), (9, 3), (10, 2), (10, 9)]:
        c.set(*p, "r")
    return c


def bloody_a():
    c = text_a("r")
    for p in [(8, 3), (6, 5), (11, 7), (12, 9), (4, 9), (3, 11), (13, 13)]:
        c.set(*p, "m")
    for x, y in [(6, 10), (6, 11), (9, 10), (9, 11), (9, 12), (2, 14), (14, 14), (14, 15)]:
        c.set(x, y, "r")
    return c


def occult_tool(i):
    if i == 1:
        return recolour(select(), {"k": "w"})
    if i == 3:
        return cauldron()
    if i == 4:
        return dagger()
    if i == 5:
        return eyeball()
    if i == 7:
        return brush("r", "m")
    if i == 8:
        return airbrush(("l", "G", "G"), "r")
    if i == 9:
        return bloody_a()
    if i in (12, 15):
        return recolour(TOOLS[i](), {"k": "r", "g": "m"})
    return TOOLS[i]()


# --- Options box -----------------------------------------------------------

GLYPHS = {
    "1": ["..k..", ".kk..", "..k..", "..k..", "..k..", "..k..", ".kkk."],
    "2": [".kkk.", "k...k", "....k", "...k.", "..k..", ".k...", "kkkkk"],
    "6": ["..kk.", ".k...", "k....", "kkkk.", "k...k", "k...k", ".kkk."],
    "8": [".kkk.", "k...k", "k...k", ".kkk.", "k...k", "k...k", ".kkk."],
    "x": [".....", ".....", "k...k", ".k.k.", "..k..", ".k.k.", "k...k"],
}


def magnification():
    """1x, 2x, 6x, 8x, 23 x 9 each: the label, then a square of the
    zoom's size at the item's right."""
    c = Canvas(92, 9)
    for i, z in enumerate((1, 2, 6, 8)):
        x0 = 23 * i
        c.grid(GLYPHS[str(z)], x0 + 1, 1)
        c.grid(GLYPHS["x"], x0 + 7, 1)
        top = 1 + (8 - z) // 2
        c.paint(rect(x0 + 22 - z + 1, top, x0 + 22, top + z - 1), "k")
    return c


def airbrush_sizes():
    """Three sprays, 24 x 24 each; the two smaller show only columns 4
    to 19 of their cell."""
    c = Canvas(72, 24)
    rng = random.Random(98)
    for i, (r, density) in enumerate(((4.2, 0.6), (7.2, 0.45), (11.2, 0.4))):
        cx, cy = 24 * i + 12, 11.5
        for y in range(24):
            for x in range(24 * i, 24 * i + 24):
                d = ((x + 0.5 - cx) ** 2 + (y + 0.5 - cy) ** 2) ** 0.5
                if d <= r and rng.random() < density:
                    c.set(x, y, "k")
    return c


def transparency(occult=False):
    """Opaque above transparent, 35 x 23 each, sharing row 22: a picture
    with a dashed selection over its right edge holding a green ball;
    opaque fills the selection with white, transparent lets the picture
    through."""
    c = Canvas(35, 45)
    for top, opaque in ((0, True), (22, False)):
        pic = rect(0, top + 1, 24, top + 19)
        c.paint(pic, "R" if occult else "y", outline="k")
        if occult:
            c.paint(rect(5, top + 8, 8, top + 16), "w", outline="k")
            c.paint(ellipse(6.5, top + 5.5, 1.2, 2.2), "O")
            c.set(6, top + 6, "y")
        else:
            c.paint(polygon([(2, top + 17), (8, top + 6), (14, top + 17)]), "b", outline="k")
            c.paint(ellipse(16.5, top + 5.5, 2.6, 2.6), "r", outline="k")
        sel = rect(19, top + 4, 34, top + 21)
        if opaque:
            c.paint(sel, "w")
        else:
            for p in sel:
                if p not in pic:
                    c.set(*p, ".")
        c.paint(dashed(path([(19, top + 4), (34, top + 4), (34, top + 21), (19, top + 21)], closed=True), 2, 2), "k")
        c.paint(ellipse(26.5, top + 12.5, 4.6, 4.6), lambda x, y: "l" if x + y < 38 + 2 * top else "G", outline="k")
    for x in range(35):
        c.set(x, 22, ".")
    return c


# --- Fonts toolbar, Stretch and Skew, program icon ---------------------------

def text_tools():
    c = Canvas(48, 15)
    c.grid([
        "................",
        "................",
        "....kkkkkk......",
        "....kk...kk.....",
        "....kk...kk.....",
        "....kk..kk......",
        "....kkkkkk......",
        "....kk...kk.....",
        "....kk....kk....",
        "....kk...kk.....",
        "....kkkkkk......",
    ], 0, 0)
    c.grid([
        "................",
        "................",
        "........kkkkk...",
        "..........kk....",
        "..........kk....",
        ".........kk.....",
        ".........kk.....",
        "........kk......",
        "........kk......",
        ".......kk.......",
        ".....kkkkk......",
    ], 16, 0)
    c.grid([
        "................",
        "................",
        "...kk.....kk....",
        "...kk.....kk....",
        "...kk.....kk....",
        "...kk.....kk....",
        "...kk.....kk....",
        "...kk.....kk....",
        "...kk.....kk....",
        "...kk.....kk....",
        "...kk.....kk....",
        "....kkkkkkk.....",
        "................",
        "..kkkkkkkkkkk...",
    ], 32, 0)
    return c


def arrow_h(c, x0, x1, y, col):
    """A two-headed arrow from x0 to x1, its shaft rows y and y + 1."""
    for x in range(x0, x1 + 1):
        c.set(x, y, col)
        c.set(x, y + 1, col)
    for k in range(4):
        for yy in range(y - k, y + 2 + k):
            c.set(x0 + k, yy, col)
            c.set(x1 - k, yy, col)


def transform(kind):
    c = Canvas(32, 32)
    blue = "b"
    if kind == "stretch-x":
        c.paint(rect(5, 15, 29, 29), "d")
        c.paint(rect(3, 13, 27, 27), "w", outline="k")
        arrow_h(c, 3, 27, 5, blue)
    elif kind == "stretch-y":
        c.paint(rect(5, 5, 18, 30), "d")
        c.paint(rect(3, 3, 16, 28), "w", outline="k")
        rotate_into(c, lambda d: arrow_h(d, 3, 28, 23, blue))
    elif kind == "skew-x":
        c.paint(polygon([(13, 15), (30, 15), (21, 29), (4, 29)]), "d")
        c.paint(polygon([(11, 13), (28, 13), (19, 27), (2, 27)]), "w", outline="k")
        arrow_h(c, 3, 27, 5, blue)
    else:
        c.paint(polygon([(5, 10), (18, 4), (18, 30), (5, 30)]) - rect(0, 30, 31, 31), "d")
        c.paint(polygon([(3, 8), (16, 2), (16, 22), (3, 28)]), "w", outline="k")
        rotate_into(c, lambda d: arrow_h(d, 3, 28, 23, blue))
    return c


def rotate_into(c, draw):
    """Draws with `draw` on a scratch canvas and copies it transposed, so a
    horizontal arrow becomes a vertical one."""
    d = Canvas(32, 32)
    draw(d)
    for y in range(32):
        for x in range(32):
            if d.get(x, y) != ".":
                c.set(y, x, d.get(x, y))


def program_icon(size):
    c = Canvas(size, size)
    s = size / 16
    pal = ellipse(8 * s, 8.6 * s, 7.3 * s, 5.8 * s) - ellipse(5.2 * s, 11.2 * s, 1.3 * s, 1.1 * s)
    c.paint(pal, lambda x, y: "T" if x + y < 17 * s else "B", outline="k")
    for (x, y, col) in [(4.2, 6.6, "r"), (7.4, 4.8, "y"), (10.8, 5.4, "l"), (12.4, 8.6, "b")]:
        c.paint(ellipse(x * s, y * s, 1.25 * s, 1.15 * s), col, outline="k" if size >= 32 else None)
    if size >= 32:
        mask, col = rod((15.0, 20.0), (30.0, 5.0), [
            (0.15, 0.5, 2.0, "r", "r", "m"),
            (0.32, 2.0, 2.2, "w", "g", "d"),
            (1.00, 1.8, 1.4, "n", "b", "n"),
        ])
        c.paint(mask, col, outline="k")
    else:
        mask, col = rod((8.0, 9.5), (15.6, 1.9), [
            (0.18, 0.3, 1.1, "r", "r", "m"),
            (1.00, 1.0, 1.0, "b", "b", "n"),
        ])
        c.paint(mask, col, outline="k")
    return c


# --- Message-box icons, 32 x 32 ----------------------------------------------

def message_body(mask, fill, lit, dark):
    """What the four icons share: `mask` with a black outline, lit from the
    top left, over a grey shadow 2 pixels down and right, which also keeps
    the outline visible on the dark themes' dialogs."""
    c = Canvas(32, 32)
    c.paint({(x + 2, y + 2) for x, y in mask}, "d")
    inner = {(x, y) for x, y in mask if all((x + dx, y + dy) in mask for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)))}

    def shade(x, y):
        up = (x - 2, y) not in inner or (x, y - 2) not in inner
        down = (x + 2, y) not in inner or (x, y + 2) not in inner
        if up and not down:
            return lit
        if down and not up:
            return dark
        return fill

    c.paint(mask, shade, outline="k")
    # A lit or shaded pixel with none like it around is noise.
    for x, y in mask:
        p = c.get(x, y)
        if p in (lit, dark) and p != fill:
            if sum(c.get(x + dx, y + dy) == p for dx in (-1, 0, 1) for dy in (-1, 0, 1)) == 1:
                c.set(x, y, fill)
    return c


def message_question():
    """A speech balloon asking."""
    balloon = ellipse(15, 13.5, 14, 12.5) | polygon([(7, 21), (7, 29), (15, 25)])
    c = message_body(balloon, "w", "w", "g")
    c.grid([
        "..bbbbbb..",
        ".bbbbbbbb.",
        "bbb....bbb",
        "bbb....bbb",
        ".......bbb",
        "......bbb.",
        ".....bbb..",
        "....bbb...",
        "....bbb...",
        "..........",
        "....bbb...",
        "....bbb...",
        "....bbb...",
    ], 10, 7)
    return c


def message_warning():
    """A yellow triangle with an exclamation mark."""
    triangle = polygon([(14, 1), (15, 1), (28, 27), (28, 28), (27, 29), (2, 29), (1, 28), (1, 27)])
    c = message_body(triangle, "y", "w", "o")
    c.paint(rect(13, 10, 16, 16) | rect(14, 17, 15, 20) | rect(13, 23, 16, 26), "k")
    return c


def message_error():
    """A red octagon with a cross."""
    octagon = polygon([(9, 1), (20, 1), (28, 9), (28, 20), (20, 28), (9, 28), (1, 20), (1, 9)])
    c = message_body(octagon, "r", "P", "m")
    for i in range(14):
        for x in range(7 + i, 11 + i):
            if 8 <= x <= 21:
                c.set(x, 8 + i, "w")
                c.set(29 - x, 8 + i, "w")
    return c


def message_information():
    """A blue disc with a lower-case i."""
    c = message_body(ellipse(15, 15, 14, 14), "b", "c", "n")
    c.grid([
        "..www.",
        "..www.",
        "..www.",
        "......",
        "wwww..",
        "wwww..",
        "..ww..",
        "..ww..",
        "..ww..",
        "..ww..",
        "..ww..",
        "wwwwww",
        "wwwwww",
    ], 12, 8)
    return c


# --- Cursors, 32 x 32 --------------------------------------------------------

def cross(dotted=False):
    """The canvas's crosshair: arms out from a hollow centre at (16, 16);
    solid arms have a white edge, dotted ones alternate black and white."""
    c = Canvas(32, 32)
    for k in range(3, 10):
        for (x, y) in [(16 + k, 16), (16 - k, 16), (16, 16 + k), (16, 16 - k)]:
            if dotted:
                c.set(x, y, "k" if k % 2 else "w")
            else:
                c.set(x, y, "k")
                for dx, dy in ((0, 1), (0, -1), (1, 0), (-1, 0)):
                    if c.get(x + dx, y + dy) == ".":
                        c.set(x + dx, y + dy, "w")
    if not dotted:
        for (x, y) in [(16 + 10, 16), (16 - 10, 16), (16, 16 + 10), (16, 16 - 10)]:
            c.set(x, y, "w")
    return c


def mono_cursor(icon, at, hotspot_in_icon):
    """A tool icon as a cursor: dark pixels black, light ones white, a
    white edge around it, placed so `hotspot_in_icon` lands on `at`."""
    c = Canvas(32, 32)
    ox, oy = at[0] - hotspot_in_icon[0], at[1] - hotspot_in_icon[1]
    for y in range(16):
        for x in range(16):
            p = icon.get(x, y)
            if p != ".":
                r, g, b = PALETTE_RGB[p]
                c.set(ox + x, oy + y, "k" if 0.3 * r + 0.59 * g + 0.11 * b < 110 else "w")
    filled = {(x, y) for y in range(32) for x in range(32) if c.get(x, y) != "."}
    for (x, y) in filled:
        for dx in (-1, 0, 1):
            for dy in (-1, 0, 1):
                if (x + dx, y + dy) not in filled:
                    c.set(x + dx, y + dy, "w")
    return c


# Hotspots: where each drawn cursor's point is, (x, y) in its 32 x 32.
CURSORS = {
    "precise": ((16, 16), lambda: cross()),
    "precise-dotted": ((16, 16), lambda: cross(True)),
    "pencil": ((9, 24), lambda: mono_cursor(pencil(), (9, 24), (1, 14))),
    "fill-bucket": ((21, 25), lambda: mono_cursor(bucket(), (21, 25), (13, 13))),
    "eye-dropper": ((9, 25), lambda: mono_cursor(dropper(), (9, 25), (1, 15))),
    "magnifier": ((14, 14), lambda: mono_cursor(magnifier(), (14, 14), (6, 6))),
    "airbrush": ((10, 12), lambda: mono_cursor(airbrush(), (10, 12), (2, 3))),
}
# Shown by the system's own cursors (cursor.rs): jspaint's file name, IDC_ name.
SYSTEM_CURSORS = {"move": "IDC_SIZEALL", "ns-resize": "IDC_SIZENS", "ew-resize": "IDC_SIZEWE",
                  "nwse-resize": "IDC_SIZENWSE", "nesw-resize": "IDC_SIZENESW"}


# --- Helpers -------------------------------------------------------------------

from pixels import PALETTE as PALETTE_RGB  # noqa: E402


def recolour(c, mapping):
    out = Canvas(c.w, c.h)
    for y in range(c.h):
        for x in range(c.w):
            p = c.get(x, y)
            out.set(x, y, mapping.get(p, p))
    return out


def to_dark(im):
    """Classic Dark's version of a classic icon: the black outline white,
    every other colour a grey from its brightness, kept apart from the
    outline and the dark face."""
    out = im.copy()
    px = out.load()
    for y in range(out.height):
        for x in range(out.width):
            r, g, b, a = px[x, y]
            if not a:
                continue
            lum = 0.3 * r + 0.59 * g + 0.11 * b
            v = 255 if lum < 8 else int(0x34 + lum * 0.36)
            px[x, y] = (v, v, v, 255)
    return out


def sheet(icons):
    im = Image.new("RGBA", (16 * len(icons), 16), (0, 0, 0, 0))
    for i, icon in enumerate(icons):
        im.alpha_composite(icon, (16 * i, 0))
    return im


def build(out):
    os.makedirs(os.path.join(out, "dark"), exist_ok=True)
    os.makedirs(os.path.join(out, "occult"), exist_ok=True)
    os.makedirs(os.path.join(out, "cursors"), exist_ok=True)
    os.makedirs(os.path.join(out, "transforms"), exist_ok=True)
    classic = [f().image() for f in TOOLS]
    sheet(classic).save(os.path.join(out, "tools.png"))
    # The spray is drawn black for Classic Dark, which turns it white:
    # red would be a grey too dark for the dark face.
    dark = [to_dark(airbrush(spray="k").image() if i == 8 else im) for i, im in enumerate(classic)]
    sheet(dark).save(os.path.join(out, "dark", "tools.png"))
    jsp = Image.open(os.path.join(JSPAINT_IMAGES, "occult", "tools.png")).convert("RGBA")
    occult = [jsp.crop((16 * i, 0, 16 * i + 16, 16)) if i in KEEP_OCCULT else occult_tool(i).image()
              for i in range(16)]
    sheet(occult).save(os.path.join(out, "occult", "tools.png"))
    magnification().image().save(os.path.join(out, "options-magnification.png"))
    airbrush_sizes().image().save(os.path.join(out, "options-airbrush-size.png"))
    transparency().image().save(os.path.join(out, "options-transparency.png"))
    transparency(occult=True).image().save(os.path.join(out, "occult", "options-transparency.png"))
    text_tools().image().save(os.path.join(out, "text-tools.png"))
    for kind in ("stretch-x", "stretch-y", "skew-x", "skew-y"):
        transform(kind).image().save(os.path.join(out, "transforms", kind + ".png"))
    program_icon(16).image().save(os.path.join(out, "icon-16.png"))
    program_icon(32).image().save(os.path.join(out, "icon-32.png"))
    for f in (message_question, message_warning, message_error, message_information):
        f().image().save(os.path.join(out, f.__name__.replace("_", "-") + ".png"))
    for name, (_, draw) in CURSORS.items():
        draw().image().save(os.path.join(out, "cursors", name + ".png"))


if __name__ == "__main__":
    build(sys.argv[1] if len(sys.argv) > 1 else APP_ART)
