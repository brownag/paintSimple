# Asset manifest

Every bitmap the app embeds, with where it came from. The files in [art/](art/) are paintSimple's own, drawn as code in [tools/art/sprites.py](../../../tools/art/sprites.py) (the function named in each row) and written there by running it. The one exception is five of the Occult tool icons, which are jspaint's own drawings (MIT, with jspaint's code: [THIRD-PARTY-NOTICES.md](../../../THIRD-PARTY-NOTICES.md)), copied from `images/occult/tools.png` of the jspaint clone at commit `53be67ab`. Nothing here derives from Microsoft's art; [research/jspaint-map.md](../../../research/jspaint-map.md) section 6 records the jspaint bitmaps these replaced and why.

[app.ico](app.ico), the executable's icon (`crates/app/app.rc`), is `art/icon-16.png` and `art/icon-32.png` in one file, also written by `convert.py`.

Each `X.png` has a generated `X.idx` beside it, which is what the app embeds (`include_bytes!` in [src/art.rs](../src/art.rs)): a palette and one index per pixel, so no PNG decoder runs at start-up. [convert.py](convert.py) writes them and refuses to run while a PNG in `art/` has no row here or a row names a missing file. After changing a drawing, review it with `tools/art/page.py`, then write the PNGs and their `.idx` files, from the repository's root:

```powershell
py -3 tools/art/sprites.py
```

```powershell
py -3 crates/app/assets/convert.py
```

| File | Drawn by | Used for |
| --- | --- | --- |
| `art/tools.png` | `TOOLS`, one function per tool | Tool box icons |
| `art/dark/tools.png` | `to_dark` of the classic icons | Tool box icons, Classic Dark |
| `art/occult/tools.png` | `occult_tool`; Free-Form Select, Line, Curve, Polygon and Ellipse are jspaint's own Occult drawings (`KEEP_OCCULT`) | Tool box icons, Occult |
| `art/occult/options-transparency.png` | `transparency(occult=True)` | Options box: selections and Text, Occult |
| `art/options-magnification.png` | `magnification` | Options box: Magnifier |
| `art/options-airbrush-size.png` | `airbrush_sizes` | Options box: Airbrush |
| `art/options-transparency.png` | `transparency` | Options box: selections and Text |
| `art/cursors/precise.png` | `cross` | Cursor: shapes, selections, eraser, text |
| `art/cursors/precise-dotted.png` | `cross(True)` | Cursor: brush |
| `art/cursors/pencil.png` | `mono_cursor` of the tool icon (`CURSORS` holds every hotspot) | Cursor: pencil |
| `art/cursors/fill-bucket.png` | as above | Cursor: Fill With Color |
| `art/cursors/eye-dropper.png` | as above | Cursor: Pick Color |
| `art/cursors/magnifier.png` | as above | Cursor: Magnifier |
| `art/cursors/airbrush.png` | as above | Cursor: Airbrush |
| `art/icon-16.png` | `program_icon(16)` | Title bar icon, taskbar's small icon |
| `art/icon-32.png` | `program_icon(32)` | Taskbar's large icon, About box |
| `art/message-question.png` | `message_question` | Message boxes: question |
| `art/message-warning.png` | `message_warning` | Message boxes: warning |
| `art/message-error.png` | `message_error` | Message boxes: error |
| `art/message-information.png` | `message_information` | Message boxes: information |
| `art/text-tools.png` | `text_tools` | Fonts toolbar: Bold, Italic, Underline |
| `art/transforms/stretch-x.png` | `transform` | Stretch and Skew dialog |
| `art/transforms/stretch-y.png` | as above | Stretch and Skew dialog |
| `art/transforms/skew-x.png` | as above | Stretch and Skew dialog |
| `art/transforms/skew-y.png` | as above | Stretch and Skew dialog |

Not in `art/`: the Zoom To Window button's glyph is this project's own pixel art, defined in [src/chrome.rs](../src/chrome.rs) (`FIT_GLYPH`). The arrow, I-beam, move and resize pointers are the system's (src/cursor.rs). Other pixel art defined in code: the radio button, its dot, the check mark and the slider thumb in src/draw.rs (98.css, MIT: THIRD-PARTY-NOTICES.md); the caption-button glyphs in src/draw.rs, the menu marks in src/menu.rs and the arrows in src/scrollbar.rs, src/panel.rs and src/draw.rs, drawn after Windows 98's; `SMOOTH_ART` in src/toolwin.rs, drawn for this project (commit 8e781d5).
