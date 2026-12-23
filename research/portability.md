# Portability: Linux and macOS beside Windows

How to make paintSimple run on Linux (Wayland and X11), macOS and Windows, and what still ties it to Windows 11. Cross-platform support is decided (the owner of this fork, 2026-12-23); Windows must keep working, but its latency and polish no longer decide the design. This file designs the change; nothing in the source has been changed for it.

Evidence labels: **[M-here]** measured or run by this research, on the Linux machine described under *What was run*; **[M]** measured earlier in this project, on the owner's Windows PC ([measurements.md](measurements.md), [languages.md](languages.md)); **[D]** vendor, project or specification documentation; **[S]** read in source code; **[R]** reasoning, not measured. `file:line` references are to commit `be46817`. Research date: 2026-12-23.

## Recommendation

1. **One shell on SDL3 for Linux, Windows and macOS, replacing the Win32 shell.** SDL3 is the only toolkit examined whose stable release has what this program's self-drawn UI needs on both Wayland and X11: popup windows placed relative to their parent, a hit test for a self-drawn title bar, clipboard data of any type, file drops, file dialogs and input methods, with an event loop the program may run from inside itself. A probe drew the caption, a menu, a submenu hanging out of the window and a stroke through paint-core's `Editor` on both **[M-here]**.
2. **Change the files in place and drop the `windows` crate from the app.** No platform trait, no second set of files, no feature flag. *What Windows loses* lists the price.
3. **Draw with the CPU renderer that exists** (`paint_core::render::render_region`) on every system. The Direct3D presenter, its shaders and the GDI presenter go.
4. **Text and codecs come mostly from crates already linked.** resvg brings `skrifa`, `harfrust`, `fontdb`, `png`, `gif`, `zune-jpeg` and `image-webp`. New: SDL3, `jpeg-encoder` and `tiff`. Pictures and text then come out the same on every system.

An earlier draft kept the Win32 shell beside an SDL one, to protect Windows' latency and features. The owner then decided that Windows only has to work (2026-12-23), which removes the reason for a second shell.

## The seam

**Where.** SDL is the platform boundary: the app calls it on every system. System-specific code of our own is left only where SDL has no answer, as small `cfg` blocks: settings paths, Cmd for Ctrl on macOS, and the icon and version resource on Windows.

**Three kinds of file.** Line counts are non-test lines, 21,055 in the app crate.

| Kind | Files | Work |
|---|---|---|
| Already portable: no `windows::` at all | `commands`, `art`, `widgets`, `args`, `settings`, and the readers `bmp`, `exr`, `hdr`, `icns`, `ico`, `pcx`, `pnm`, `psd`, `qoi`, `svg`, `tga`, `util` (3,459 lines) | None, beyond `settings.rs:276`, which compares paths without case, and `settings.rs:197`, which stores them lossily: both wrong on Linux |
| Whole file is the OS | `flip`, `canvas_gpu`, `gdi`, `text`, `ime`, `cursor`, `clipboard`, `transfer`, `filedialog`, `integration`, `timing`, `codec/wic` (3,460 lines) | Delete `flip`, `canvas_gpu` and `integration`. Rewrite the rest under the same names |
| Mixed: logic and Win32 in one file | `ui`, `menu`, `panel`, `frame`, `screen`, `files`, `dialogs`, `toolwin`, `chrome`, `draw`, `codec`, `codec/encode`, `shared`, `jobs`, `recovery`, `colorpick`, `scrollbar`, `main` (about 14,000 lines) | Keep the logic, replace the calls: below |

About 6,500 lines of Win32 go and 2,500-3,500 come in **[R]**.

**Inside the mixed files.** They import about 100 functions and types and 210 constants from `windows` (counted by script from their `use` lines) **[S]**. Most of that is vocabulary, not behaviour, so:

- **`sys.rs`** defines plain `RECT`, `POINT`, `SIZE`, key and `DT_*` names with the shapes the code already uses. The layout and drawing code then compiles with only its `use` lines changed; `scrollbar` needs only `RECT`, and `colorpick` only `RECT`, `HWND` and constants **[S]**.
- **`uitext`** takes five functions out of `draw.rs` (`fonts` 103, `measure` 126, `char_edges` 148, `measure_wrapped` 171, `Painter::text` 606). `Painter` already draws everything else on a `&mut [u32]`.
- **`window`** holds about fifteen functions for what `ui`, `menu`, `panel` and `screen` ask of a window: create (main, dialog, tool, popup, fullscreen) and close, invalidate, present a pixel buffer, timers, mouse capture, title, pointer, focus, enable, size and scale, waking the loop from a worker, and a nested loop until a dialog closes.
- **Event handlers take decoded values.** `on_wheel`, `on_key`, `on_char`, `on_button` and `on_mouse_move` (`ui.rs:779`, `1097`, `1153`, `1713`, `1736`) take `WPARAM`, `LPARAM` or a UTF-16 unit today. One SDL event loop replaces the window procedures (`ui.rs:1526-1950`, `panel.rs:2469-2782`).

**Seams that already exist** and need no design: the `TextRenderer` trait (`crates/core/src/editor/text.rs:99`), `Editor`'s neutral `Pointer`, `Key`, `Mods`, `Response` and `Cursor`, the menu state machine behind its `Env` trait (Win32 starts at about `menu.rs:935`), `panel.rs`'s queued `Op`s (`828-840`), the `Transfer` enum for drops (`transfer.rs:30-39`).

### Target layout

```
crates/core/            unchanged
crates/gdi-oracle/      kept as a Windows-only test of paint-core; an empty crate elsewhere
crates/app/build.rs     only the icon and version resource, only for Windows
crates/app/src/
    sys.rs              new: shared vocabulary
    uitext.rs           new: interface text, out of draw.rs
    window.rs           new: SDL windows, events and presentation
    flip, canvas_gpu, canvas.hlsl, integration   deleted
    <all other files>   where they are now
packaging/linux/        .desktop, AppStream metadata, icon sizes
packaging/macos/        Info.plist, .icns
```

## What Windows loses

| | Today | With the SDL shell |
|---|---|---|
| Click to pixel | 12.3 ms median **[M]** | About 8 ms more: SDL's window surface is a `BitBlt` ([SDL_windowsframebuffer.c:116][sdl]) **[S]**, and that kind of presenter measured 7.5-8.1 ms slower **[M]**. Accepted by the owner |
| Start-up | 60.4 ms to the first frame **[M]** | Near that with the window surface **[R]**. SDL's GPU renderer would wait for a D3D11 device, which took until 164-212 ms after launch on that PC **[M]** |
| Snap layouts on the maximise button | Yes | No: SDL's hit test never answers `HTMAXBUTTON` **[S]** |
| HEIC, AVIF, camera raw, JPEG XR, DDS, JPEG XL | Through Windows' codecs | Not at first; see *Codecs* |
| Text drawn into pictures | GDI's pixels, as classic Paint | The new rasteriser's, the same on every system |
| Pictures dragged out of a browser | File contents by name | Only when the browser offers a file **[S]** |
| *Add to Explorer*, *Hide "Edit with Paint"* | Menu items | Gone; Windows' own *Open with* still works |

Any of these can come back later as a small Windows-only module if it is missed.

**Upstream.** The `upstream` remote is github.com/Ikkoru/paintSimple, whose plan says Windows only; `origin` is this fork, github.com/brownag/paintSimple. Fixes to `paint-core`, the codecs and other portable files still merge. Changes to the replaced files will conflict and need porting by hand: 30 of the 101 commits to `crates/` touch the whole-OS files and 46 touch the five glue files **[M-here]**.

## Backend choices

Versions from crates.io on 2026-12-23.

### Windowing: SDL3

| | Wayland popups | X11 popups | Clipboard pictures, file drops | Nested loop | Verdict |
|---|---|---|---|---|---|
| **SDL 3.4.22** (`sdl3-sys` 0.7.4) | Yes: `SDL_CreatePopupWindow` makes an `xdg_popup` **[S]** | Yes | Yes: any MIME type; `text/uri-list` drops **[S]** | Yes **[M-here]** | **Use** |
| winit 0.30.13 (stable) | No `xdg_popup` in its source **[S]** | Hand-made | No Wayland drops, no clipboard **[S]** | Callback loop | No |
| winit 0.31.0-beta.5 | Yes | Changelog names Wayland, Windows and macOS, not X11 ([v0.31][winit31]) **[D]** | Yes, new in beta 4 | Callback loop | Beta; look again when stable |
| smithay-client-toolkit 0.21.1 + x11rb 0.14.0 | Yes | Hand-made | By hand | Yes | Two shells for Linux, a third for macOS |
| GTK 4 | Yes | Yes | Yes | Yes | A widget toolkit under a program that draws its own widgets; LGPL library to ship on macOS |

- **Licence**: SDL is zlib, `sdl3-sys` is Zlib **[S]**: compatible with MIT, one more entry in [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md).
- **Linking**: static. The probe, with paint-core inside, is 4.8 MB and needs only libc, libm and libgcc_s; SDL loads the Wayland and X11 libraries at run time, so one executable serves both **[M-here]**.
- **Binding**: `sdl3-sys` (raw), not `sdl3`. The app already writes documented `unsafe` around a C API, and the raw crate has the whole of SDL.
- **Build cost**: a C compiler, CMake and the X11 and Wayland development headers. `build-from-source-static` failed here because the `libXss` header is missing; SDL built by CMake with `-DSDL_X11_XSCRNSAVER=OFF` and without audio, joystick and camera took 25 s **[M-here]**. That build also turned IBus support off for want of its headers, so release builds need a machine with the full list.

### What Wayland forbids, and what follows

- **A window cannot place itself or learn where it is** ([SDL's Wayland notes][sdlway]) **[D]**. Dialogs and tool windows become child windows the compositor places; `toolwin.rs:52` (`place`) and the saved window position do nothing there. Size and maximised state are still restored.
- **Popups must be placed against their parent** and touch it ([xdg-shell][xdg]) **[D]**. Menus and combo lists already are relative to the window. `Env::work_area` has no true answer on Wayland, so SDL's sliding constraint keeps menus on screen.
- **No menu grab.** SDL never calls `xdg_popup.grab` **[S]**. A click elsewhere in the program reaches the main window, which closed the menu in the probe **[M-here]**; a click in another program has to be noticed as lost focus (not tested).
- **Fractional scale is exact.** At a scale of 1.8 the probe's 700x460 window got a 1261x829 buffer, and a screen capture held only the six colours drawn, so nothing was resampled **[M-here]**. PLAN.md's *100% zoom* and *UI scale* rows hold unchanged with `SDL_GetWindowDisplayScale` for dpi / 96.
- **Capture is implicit**: a drag keeps its window until the button is released, which is all `SetCapture` is used for in strokes.

### Presentation

**Start with SDL's window surface** (`SDL_GetWindowSurface`, `SDL_UpdateWindowSurfaceRects`) on every system: one path, no renderer to create, and on Windows no wait for Direct3D. The probe did not try it. If it disappoints, the fallback is what the probe did measure: the CPU renderer, then `SDL_UpdateTexture` of the changed rectangle and `SDL_RenderPresent`. At 1261x829, `render_region` over the whole view took 1.20 ms and upload with present 0.72 ms (medians of 13 frames, Radeon 780M) **[M-here]**. SDL has no shared-memory framebuffer for Wayland (its Wayland backend defines none) **[S]**, so even `SDL_GetWindowSurface` goes through a GPU texture there: a machine without working OpenGL or Vulkan falls back to Mesa's software driver. softbuffer 0.4.8 would avoid that and is the fallback if it matters.

### Text

- **Rasterising**: `skrifa` 0.50 (MIT or Apache-2.0, already linked) reads outlines and runs TrueType hinting; `Target::Mono` with an unsmoothed `tiny-skia` fill gives aliased text. Liberation Sans at 8 points in the probe's menus looks like Windows 98's interface text **[M-here]**, judged by eye.
- **It will not match GDI pixel for pixel**, and the fonts differ. Text tests on Linux use a bundled font and their own reference pictures. A picture's text is pixels once put down, so files are unaffected.
- **Interface font**: `draw.rs:90` asks for Microsoft Sans Serif, which Linux and macOS lack or cannot be counted on to have. Bundle Liberation Sans Regular and Bold (about 0.8 MB, SIL OFL 1.1 [liberation][liberation]) **[D]**: interface metrics are then the same on every machine.
- **Shaping and fallback**: `harfrust` and `fontdb`, both linked. `fontdb` listed 471 faces in 214 families in 27 ms here **[M-here]**, so it runs on first use, as the list does today (`toolwin.rs:172`).
- **Vertical text** names three Windows fonts (`text.rs:53`). Elsewhere it takes any installed font that has the character, with Noto Sans CJK first.

### Input methods

SDL carries `text-input-v3` on Wayland, IBus and Fcitx, and Cocoa's marked text **[S]**. One difference matters: on Windows the IME draws its own composition window at the caret (`ime.rs`); SDL hands over the unfinished text and the program must draw it. The text box and `panel.rs`'s edit boxes need an underlined run at the caret. Not tested: no input method is installed here.

### Clipboard, drops and dialogs

- **Clipboard**: write `image/png` and `image/bmp`, read either, `text/uri-list` and text, through `SDL_SetClipboardData` and `SDL_GetClipboardData` **[S]**. A Wayland or X11 selection dies with its owner unless a clipboard manager keeps it; Windows keeps it.
- **Drops**: files and text only. SDL's source says so in a comment, "TODO: SDL Support more mime types" **[S]**, so a picture dragged out of a browser arrives only when the browser offers it as a file.
- **File dialogs**: SDL uses the desktop portal, with zenity as the other driver **[S]**. They answer by callback; the nested loop that dialogs need anyway makes them synchronous again.
- **The chosen file type is lost.** SDL passes -1 for the filter from the portal ("TODO: Fetch the index of the filter that was used"), from zenity and on macOS **[S]**, although the portal reports `current_filter` ([FileChooser][portal]) **[D]**. *Save As* depends on it, because five BMP depths share `*.bmp` (`files.rs:72-84`). The program must ask for the kind itself, in a small dialog after the name, when the extension leaves a choice.

### Codecs in place of WIC

| Format | Every system | New crate |
|---|---|---|
| PNG, GIF | `png`, `gif`, read and write | No |
| JPEG | `zune-jpeg` reads; `jpeg-encoder` 0.7.1 writes ((MIT or Apache-2.0) and IJG) | One |
| TIFF | `tiff` 0.11.3 (MIT), LZW both ways | One; its own dependencies are linked already |
| WebP | `image-webp` reads | No |
| BMP, ICO, CUR, EXR, SVG and the other own readers | As they are | No |
| JPEG XL | `jxl-oxide` 0.12.6 (MIT or Apache-2.0); [codecs.md](codecs.md) measured what it costs in size | Optional |
| HEIC, AVIF | Not at first. Later, if wanted: ImageIO on macOS, WIC on Windows, libheif (LGPL, loaded at run time) on Linux | Later |
| JPEG XR, DDS, camera raw | Not offered | |

Encoding 4000x4000 at the app's JPEG quality took 164 ms and TIFF with LZW 385 ms, and the TIFF read back identical **[M-here]**. WIC as used here applies no colour profile, so the crates lose nothing there. `wic.rs` also applies EXIF orientation and composes a GIF's first frame on its logical screen: the replacement has to do both. The Store offer (`files.rs:429`) goes; an unsupported file gets a plain message.

### Settings, recovery, integration

- **Paths**: Windows keeps `%APPDATA%\paintSimple`. Linux ([XDG base directories][xdgdir]) **[D]**: `settings.ini` in `$XDG_CONFIG_HOME/paintSimple`, recovery in `$XDG_STATE_HOME/paintSimple`. macOS: `~/Library/Application Support/paintSimple`. The portable `data` folder beside the executable works everywhere.
- **Recovery lock**: `recovery.rs:168-178` opens the lock file unshared and delete-on-close. Elsewhere, `std::fs::File::try_lock`, and delete on a clean exit; a lock left behind by a crash is unlocked, which is what the next start tests for.
- **Explorer's entries** become the `.desktop` file's `MimeType` line on Linux and `CFBundleDocumentTypes` on macOS, installed with the package. *Add to Explorer* and *Hide "Edit with Paint"* leave the menu on every system.
- **History budget**: `main.rs:90-98` reads physical memory; `SDL_GetSystemRAM` gives it.
- There is no single-instance logic, printing or wallpaper to port ([PLAN.md](../PLAN.md), Removed).

### Smaller Windows features

| Windows feature | Becomes |
|---|---|
| Low-Latency Drawing (tearing) | Item removed |
| Turning off DWM's window animation | Dropped |
| System pointers, message-box icons and sounds | SDL's system pointers. Message-box icons need drawing in the project's own art; no sounds |
| Moving, edge resizing, double-click to maximise | Still work, through SDL's hit test; macOS edge resizing is unproven |

## What ties it to Windows 11 today

The code asks for less than the wording says: no version check, and the two Windows 11 calls (square corners, `frame.rs:262`) ignore failure. Whether Windows 10 runs it well is untested; its manifest entry covers Windows 10 and 11 alike.

| Item | Where | Do |
|---|---|---|
| "Windows only", "for Windows 11" | `README.md:4`, `8`, `CLAUDE.md:3`, `PLAN.md:7`, `13`, `17`, `dialogs.rs:759` (About box), winget `ShortDescription`, `Cargo.toml` description | Reword. `CHANGELOG.md:23` records the past: keep |
| Build script | `build.rs`: `.rc` file, `fxc.exe`, delay-load; panics at line 105 without the Windows SDK | Keep only the icon and version resource, and only when `CARGO_CFG_TARGET_OS` is `windows`. Shaders and delay-load go |
| Dependencies | `crates/app/Cargo.toml`: `windows`, `windows-core` for every target | Remove from the app |
| Toolset pin | `.cargo/config.toml`: `VCToolsVersion = "14.44.35207"` | Remove; it describes the original author's PC. `crt-static` is already limited to one target: keep, and add the ARM64 one |
| x64 only | `PLAN.md:13`, `installer/paintSimple.iss:40-41`, winget manifests | Allow ARM64: the source type-checks for it **[M-here]** |
| Manifest and version resource | `app.manifest`, `app.rc` | Keep, Windows only |
| Vertical fonts "present on every Windows 11" | `text.rs:50-53` | Any installed font that has the character |
| Explorer entries, "Edit with Paint" | `integration.rs` | Remove |
| Installer, winget | `installer/`, `.claude/skills/release` | Remove; a portable zip is enough for Windows |
| `gdi-oracle` | Fails to compile off Windows, inside `windows-future` **[M-here]** | Gate with `#![cfg(windows)]` and a target dependency. Its results pin paint-core's rasterisers, which run everywhere |
| `py -3` | 33 files of docs, skills and tools | `python3` in the docs, noting `py -3` for Windows |
| `tools/appdrive`, `tools/bench`, `tools/harness`, `installer_test.py` | ctypes, `SendInput`, `PrintWindow`, the registry | Remove once the new driver covers their checks (milestones 3 and 4) |
| `tools/art/page.py` | Uses Windows only to draw the system pointers | Skip those elsewhere |
| `notices_check.py`, `licences.py`, `release.py` | One target's crates | Take a target; each package's notices list its own crates |
| `break_check.py`, `descriptions.py`, `make_heic.py`, `convert.py` | No Windows API | Nothing |

## Tests and tools

- **On every system**: `cargo test -p paint-core` (passes here today), and the app's unit tests for menus, forms, layout, settings, recovery and codecs, once milestone 1 lets the crate compile.
- **Windows itself**: the same unit tests and a run by hand on the owner's PC. The appdrive scripts drive Win32 windows and messages and do not carry over; `gdi-oracle` does, since it tests only paint-core.
- **Linux driver**: a compositor without a screen, a virtual pointer and a screen grab. This research used exactly that: sway with `WLR_BACKENDS=headless`, a 40-line client of `zwlr_virtual_pointer_manager_v1`, and `grim`. It leaves the user's own desktop alone and would run in CI. The app's test verbs (`files::test_command`, sent today by `WM_COPYDATA`) read lines from standard input instead.

## What was run

Ubuntu 24.04.5, kernel 6.17, x86_64, Radeon 780M; rustc 1.99.1; sway 1.9, Xwayland 23.2.6. The probe ran in two sway instances of its own without a screen, one drawing in software at scale 1, one on the GPU at scale 1.8. All of it lived in a scratch folder; the repository was not touched.

| Test | Result |
|---|---|
| `cargo test -p paint-core` | 277 passed, 5 ignored; `checklist.rs` 28 passed |
| `cargo check -p paint-core` for `aarch64-apple-darwin` | Passes |
| `cargo check -p paintsimple` on Linux | Fails in `build.rs:105` (no `fxc.exe`). With the script stubbed it fails in the dependency `windows-future`, before any of the app's own code |
| Clippy, whole workspace, `x86_64-` and `aarch64-pc-windows-msvc`, build script stubbed | Both pass without a warning |
| SDL probe, Wayland | Self-drawn caption, menu, submenu reaching below the window, pencil stroke through `Editor`, menu closed by a click outside, nested modal loop: all work. A popup took 20 ms to create and present (software compositor) |
| SDL probe, X11 (Xwayland) | The same menus, and the nested loop, when sway tiled the window. **When sway floated it, the first press moved the window instead of reaching the program**, also with the hit test off. Wine's X11 window did not do this under the same sway. Cause not found |
| First frame from launch, GPU compositor, median of 20 | Wayland 83 ms (OpenGL) and 77 ms (Vulkan); X11 152 ms. Most of it is creating the window and its renderer. Not comparable with the Windows figures: another PC, another method |
| paintSimple 0.1.2's published `.exe` under Wine 9.0 | Starts with either presenter; tools, canvas and a stroke work. The caption is missing, the menu bar is cut in half and menu labels are unreadable |

**Not tested**: anything on Windows or macOS; GNOME, KDE and a real X server; a real mouse at a high polling rate; click-to-pixel time on Linux; input methods; clipboard, drops and file dialogs (read in SDL's source only); several monitors.

## Milestones

Work happens on a branch. `master` stays the working Win32 program until milestone 5, so there is always a Windows version that runs.

1. **It compiles without the `windows` crate**, module by module: `main.rs` lists only the modules already converted, and each other file waits, unedited, for the milestone that needs it (the owner's choice, 2026-12-23, over stubbing every file at once). Delete the presenters, shaders and `integration`; add `sys.rs` and `uitext.rs`; reduce `build.rs`; gate `gdi-oracle`; free the layout, menu, panel, settings, codec and recovery logic, the recovery lock included. *Check:* `cargo test --workspace` on Linux runs the app's portable unit tests, about 135 of them.
2. **Services without a window.** Codecs, text, paths. *Check:* round trips for every save format, EXIF orientation, text reference pictures.
3. **A window that paints.** Main window, chrome, canvas, tools, keys, wheel, scroll bars, pointers. *Check:* the Linux driver draws with every tool and compares the saved picture with one made through paint-core directly; the same source builds, opens and draws on the Windows PC.
4. **Menus, dialogs, tool windows, fullscreen.** *Check:* the driver opens every menu and dialog in all three themes, on Wayland and X11, at scales 1 and 1.8. The floating-window fault above is settled here.
5. **Desktop features; first Linux and Windows builds.** Clipboard, drops, file dialogs with the file-kind question, input methods, `.desktop` file, notices, packages. *Check:* pictures go both ways between paintSimple and GIMP and a browser; a run by hand on GNOME, KDE and the Windows PC. Then the branch becomes `master`.
6. **macOS** (needs a Mac; none of it can be tested here). Cmd in place of Ctrl in `commands.rs`, files opened from Finder, `.app` bundle, icon, signing. Two known gaps in SDL's Cocoa backend: its hit test acts only on the draggable area, not on edges **[S]**, so edge resizing depends on macOS doing it for a borderless window; and it never turns off AppKit's merging of mouse moves **[S]**, which could coarsen fast strokes **[R]**. *Check:* a window that draws and saves; the menus and dialogs by hand on one Retina and one ordinary display; a bundle that opens on a second Mac.

## Edits to make in the documents

For the change that starts milestone 1; none has been made.

| Row | Now | Becomes |
|---|---|---|
| PLAN.md, Goal | "A native, Windows-only replacement for Microsoft Paint" | "A native replacement for Microsoft Paint, for Windows, Linux and macOS" |
| Decisions, Platforms | "Windows only (Windows 11 x64)" | "Windows (10 and 11, x64 and ARM64), Linux (Wayland and X11), macOS (Apple silicon). One SDL3 shell", source: user. Windows 10 and ARM64 once tried |
| Decisions, Language | "Rust (stable, MSVC target) with Microsoft's `windows` crate; no GUI framework" | "Rust (stable); SDL3 through `sdl3-sys` for windows, input and presentation only" |
| Decisions, Window frame | "with Windows 11 snap layouts on the maximise button" | Remove the clause |
| Decisions, Pixel output | "GDI is the test oracle" | Add "text excepted, which `skrifa` draws" |
| Decisions, Windows integration | Explorer verb, Open with | ".desktop file on Linux, document types on macOS, *Open with* on Windows" |
| Decisions, Name | "settings under `%APPDATA%\paintSimple`" | Add the XDG and Library paths |
| Decisions, Window animation | DWM transitions off | Remove |
| Decisions, Read formats | "every WIC codec Windows has" | "Rust decoders for PNG, JPEG, GIF, TIFF and WebP beside the own readers" |
| Architecture: Threads, Input, Presentation, UI, Menus, Fullscreen, Window frame, Dialogs, Services, Settings, Crates, Start-up budget | Win32 described as the only way | Rewrite for the SDL shell |
| Scope: Read formats, Save formats, Vertical text, Input methods, Pictures from other programs | WIC, three Windows fonts, the composition window | Rewrite: own decoders, any installed font, composition drawn by the program |
| Assets | Pointers, message-box icons and sounds are Windows' own | "Own icons, system pointers, no sounds" |
| Windows integration (section) | | Replaced by a *Packages* section for the three systems |
| Toolchain | One target, toolset pin, dependency list, checks | Three targets; the pin goes; `sdl3-sys`, `jpeg-encoder` and `tiff` replace `windows` |
| CLAUDE.md:3, Layout, Build traps, Running it in tests | "Windows-only", "Rust on raw Win32" | Describe the SDL shell and the Linux driver; drop the removed tools |
| README.md:4, 8, 19, 29 | "for Windows 11", "Both need 64-bit Windows" | Name the three systems; drop the 60 ms figure until it is measured again |
| `languages.md:89` | "Cross-platform. None for the shell." | Point here |

## Risks

1. **The largest files change at once.** The logic in `ui`, `menu` and `panel` is to be moved, not rewritten; their unit tests and the unchanged program on `master` are the reference.
2. **SDL on compositors that were not tried**, and the unexplained floating-window fault under X11. GNOME is the one to try first.
3. **The window surface is untried here**, and on Windows its start-up figure is reasoning. The renderer path is the measured fallback.
4. **SDL is a C library in the build**: a C compiler and CMake for everyone who builds, and development headers on Linux.
5. **macOS is planned from source reading alone**; without Apple's paid signing, Gatekeeper warns or blocks.
6. **Upstream changes to the replaced files** have to be ported by hand.

## Decisions

Made by the owner, 2026-12-23: cross-platform; Windows must keep working but need not keep its latency or polish; no winget; the name is not important.

Taken as defaults unless the owner says otherwise:

1. **Interface font**: bundle Liberation Sans on every system.
2. **Save As** asks for the file kind in the program's own small dialog, only when the extension leaves a choice.
3. **HEIC and AVIF**: left out at first, on every system.
4. **Packages**: `.tar.gz` with the `.desktop` file for Linux, then Flatpak; a portable zip for Windows.
5. **macOS**: menus inside the window, with Cmd shortcuts.
6. **Name**: keep paintSimple for now, without upstream's winget and installer identifiers.

[sdl]: https://github.com/libsdl-org/SDL/blob/release-3.4.22/src/video/windows/SDL_windowsframebuffer.c
[sdlway]: https://github.com/libsdl-org/SDL/blob/release-3.4.22/docs/README-wayland.md
[winit31]: https://github.com/rust-windowing/winit/blob/master/winit/src/changelog/v0.31.md
[xdg]: https://gitlab.freedesktop.org/wayland/wayland-protocols/-/blob/main/stable/xdg-shell/xdg-shell.xml
[portal]: https://github.com/flatpak/xdg-desktop-portal/blob/main/data/org.freedesktop.portal.FileChooser.xml
[xdgdir]: https://specifications.freedesktop.org/basedir-spec/latest/
[liberation]: https://github.com/liberationfonts/liberation-fonts/blob/main/LICENSE
