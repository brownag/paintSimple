# paintSimple

A native replacement for Microsoft Paint for Windows, Linux and macOS: Windows 98-style, self-drawn UI, Rust, one SDL3 shell ([research/portability.md](research/portability.md)), no GUI framework.

**This branch (`cross-platform`) is moving from Win32 to SDL3** (PLAN.md, Milestones). It draws with every tool, opens, saves and recovers files, and has its menus, dialogs, tool windows and fullscreen modes, on Linux and Windows. The clipboard, drops and input methods come with milestone 5: `main.rs` lists only the modules converted so far, and `#[expect(dead_code)]` marks code that waits for them. The complete Win32 program is on `master`; the appdrive tools and the release steps below apply there.

- [PLAN.md](PLAN.md) holds the decisions, architecture, scope and milestones. Read it before any work; a change to a decision goes there, with its reason.
- [research/](research/) holds the evidence behind the plan, one topic per file; [research/jspaint-map.md](research/jspaint-map.md) maps jspaint's code with `file:line` references.
- `..\jspaint` is the behaviour spec (MIT, mapped at commit `53be67ab`): read it, never edit it. A source file holding ported code says so at its top and points to [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md), which carries the licence of every project code is ported from.
- ReactOS Paint is LGPL: read it for classic Paint's behaviour, never copy or translate its code.

## Layout

- `crates/core` (`paint-core`): document, view geometry, coverage masks, rasterisers, fills, brushes, undo history, software rendering. `#![forbid(unsafe_code)]`; everything in it runs under `cargo test`.
- `crates/gdi-oracle`: test-only and Windows-only (an empty crate elsewhere); draws through GDI into a DIB section and compares paint-core's rasterisers with it, pixel for pixel and path vertex for vertex. The million-case runs: `cargo test --release -p gdi-oracle --tests -- --ignored --nocapture`. [research/gdi-raster.md](research/gdi-raster.md) records the GDI rules and Paint's pen choices.
- `crates/app` (`paintsimple`, builds `paintSimple.exe`): the shell, moving from Win32 to SDL3. Every `unsafe` block carries a `// SAFETY:` comment; clippy enforces it.
- `installer`: the Inno Setup script; `tools/release.py` compiles it.
- `tools/driver`: the Linux test driver ("Running it in tests"). A cargo project of its own, built from its folder.
- `tools/harness` (`psh`): start-up, click-to-photon and command timing, for paintSimple or any program. A cargo project of its own, built from its folder; its README has the commands.
- `tools/bench`: the comparison with Windows 11 Paint and jspaint that [research/measurements.md](research/measurements.md) records: its pictures, opening each program in place, the set-up clicks and keys. Its README is the recipe. All of it is real input (`SendInput`), so it runs only when nobody is using the PC.
- `tools/art`: paintSimple's own art, every bitmap the app embeds ([crates/app/assets/MANIFEST.md](crates/app/assets/MANIFEST.md)). `sprites.py` draws it as code (grids and shapes, [pixels.py](tools/art/pixels.py)). `py -3 tools/art/page.py` writes a draft of the PNGs and `tools/art/out/icons.html`, which shows each bitmap and glyph beside the jspaint bitmap it replaced, on the colour the app draws it on, per theme (`icons.html#dark,4` picks theme and zoom); a drawing reaches the app only once the owner approves it, through `py -3 tools/art/sprites.py` and `crates/app/assets/convert.py`.
- `research/probes/`: the planning phase's start-up probes, kept as the evidence behind [languages.md](research/languages.md).

## Build and check

```powershell
cargo build --release
```

```powershell
cargo fmt --all -- --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace
```

On Windows, `.cargo/config.toml` links the CRT statically (x64 and ARM64), and the manifest goes in through `crates/app/app.rc`. `py -3 research/probes/pe_info.py target/release/paintSimple.exe` shows the imports: expect no `VCRUNTIME140.dll`.

An executable for other people comes from `py -3 tools/release.py`, never from a plain `cargo build --release`, which leaves crate source paths holding the Windows user name in it. The script maps them away, builds into `target/dist`, fails if the executable still holds a local path, and makes a release's two downloads from it: the installer ([installer/paintSimple.iss](installer/paintSimple.iss), Inno Setup 7) and the portable zip. `py -3 tools/installer_test.py` then tries both, under a name and a registry key of their own that leave an installed paintSimple alone: run it after a change to the installer, the data folder or Explorer's entries. A release is prepared with the `/release` skill ([.claude/skills/release/SKILL.md](.claude/skills/release/SKILL.md)), run by hand: [CHANGELOG.md](CHANGELOG.md)'s `Unreleased` section collects the user-visible changes between releases, and `.claude/releases/<version>/` keeps the notes as Claude delivered them, which the next release compares with what the owner published.

**Linux.** SDL is built from its own source. On Ubuntu that needs (the list follows SDL's `docs/README-linux.md`, less what the parts switched off need; not yet tried on a fresh system):

```bash
sudo apt-get install build-essential cmake pkg-config libx11-dev libxext-dev libxrandr-dev libxcursor-dev libxfixes-dev libxi-dev libxss-dev libxtst-dev libwayland-dev libxkbcommon-dev libegl1-mesa-dev libgles2-mesa-dev libdbus-1-dev
```

Optional, each adding what SDL can use: `libdecor-0-dev` (window borders under GNOME), `libibus-1.0-dev` (input through IBus), `libgl1-mesa-dev`, `libdrm-dev libgbm-dev` (running with no display server), `libfribidi-dev libthai-dev`, `liburing-dev`. SDL takes what it finds when it is configured, so after installing one, `cargo clean -p sdl3-sys`.

**Windows from Linux.** The cross-build needs `cmake`, `g++-mingw-w64-x86-64` and `rustup target add x86_64-pc-windows-gnu`, and its tests need `wine`:

```bash
python3 tools/windows_build.py          # the release .exe, checked for imports and local paths
python3 tools/windows_build.py --test   # the unit tests under Wine, in a prefix of their own
```

To prove a new test fails, `py -3 tools/break_check.py <file> <old> <new> -- <cargo test arguments>` breaks the line it guards, runs it and restores the file byte for byte. After a change to a `Cargo.toml` or `Cargo.lock`, `py -3 tools/notices_check.py` fails when [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) misses a crate linked in, and `py -3 tools/licences.py` writes the crates' licence texts, which the About box shows, to [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt); `tools/release.py` refuses to build when either is out of date. `py -3 tools/descriptions.py list` writes every status-bar description to `descriptions.md` for rewording, and `apply` writes the reworded column back into the source.

## Running it in tests

**On Linux**, [tools/driver](tools/driver/src/main.rs) starts a headless sway of its own, with its own folders and no way to the desktop or its D-Bus, and removes all of it however it ends. It needs `sway`, `grim` and `Xwayland`. From its folder, after `cargo build --release` in the root:

```bash
cargo run --release -- smoke --exe ../../target/release/paintSimple   # window, input, caption buttons: 2 s
cargo run --release -- tools --exe ../../target/release/paintSimple   # every tool: 12 s
cargo run --release -- menus --exe ../../target/release/paintSimple   # every menu and command, by mouse and keyboard: 40 s
cargo run --release -- dialogs --exe ../../target/release/paintSimple   # dialogs, message boxes, tool windows, fullscreen: 20 s
```

Each runs on Wayland and X11 at scales 1 and 1.8, side by side; `--backend`, `--scale` and, for `tools`, `--only <scenario>` choose. `--out <folder>` keeps the pictures `menus` and `dialogs` take in all three themes. `tools`, `menus` and `dialogs` also take `--wine` with the Windows program from `tools/windows_build.py` (1 to 4 minutes each). `tools` gives the same steps to the window and to `paint_core::Editor` and compares the saved pictures, and the screen where it is exact, pixel for pixel: run it after a change to input, tools, zoom, scrolling or files. Run `menus` after a change to the menus, the layout or a command, and `dialogs` after one to a dialog, a tool window, `panel.rs` or fullscreen. The program answers its verbs (`layout`, with open menus, dialogs and tool windows in it, `state`, `command`, `file`, `answer`: [testing.rs](crates/app/src/testing.rs)) on standard input with `--unattended`. Never open a test window on the owner's desktop.

**On Windows, for `master`:** The options for tests and measurement are in [crates/app/src/args.rs](crates/app/src/args.rs) (`--presenter`, `--pos`, `--noactivate`, `--exit-after-first-frame`, `--timing-log` and others). Open test windows with `--noactivate` at a `--pos` on a chosen monitor; drive them by posting mouse messages to the `paintSimple.View` window, which leaves the real cursor alone. [tools/appdrive/appdrive.py](tools/appdrive/appdrive.py) does this (open, pick a colour, drag an opacity slider, draw a stroke, Ctrl+wheel) and captures the window with `PrintWindow`, which stays right while other windows cover it, as a screen grab does not. Its `key` gives a key Ctrl, Shift or Alt through the app's own input state, leaving the real keyboard and focus alone. It starts the app `--unattended` with a `--data-dir` of its own whose settings keep the colour box across the window's foot (`color_box_in_tool_box=True` puts it in the tool box's column; without the key the program would choose from the main screen's height), so no message box or file dialog shows (a message box is logged to `messages.log` and answered from a queue; a file dialog takes a queued path, Cancel when none is queued) and the owner's settings and crash recovery stay untouched; its `command`, `file`, `answer` and `drop` drive the File menu's flows, and `command` also opens the dialogs and tool windows and sets the theme. [tools/appdrive/compare.py](tools/appdrive/compare.py) runs a scenario covering every overlay in both presenters and fails when their pixels differ or a window-only behaviour (keys, the colour swap) is wrong: run it after a change to rendering, marks or input. [tools/appdrive/menus.py](tools/appdrive/menus.py) runs every menu item by mouse and by keyboard (Cut, Copy and the Explorer entries only highlighted, since they change the clipboard or the machine), the menu loop, the scroll bars and the recent files, checks each effect a capture or the window's geometry shows, and captures every menu open in all three themes: run it after a change to the menus, the chrome, the layout or a command. [tools/appdrive/dialogs.py](tools/appdrive/dialogs.py) captures the frame, every dialog, a message box and the tool windows in all three themes and checks the frame's hit test (`HTMAXBUTTON` over the maximise button is what offers snap layouts): run it after a change to the frame, a dialog or `panel.rs`, with [tools/appdrive/effects.py](tools/appdrive/effects.py), which checks what the dialogs, the tool windows, the caption buttons, fullscreen and panning do to the picture and the window. A dialog's own messages (a value out of range) show even `--unattended`: a test that opens the dialog closes them. `SendInput` moves the user's mouse: ask before using it. appdrive's one use of it, a move of zero pixels that wakes displays Windows has turned off, the owner has agreed to; a test on the DisplayPort monitor (the 200% one, `--monitor 2`) fails while that monitor is switched off at its own button, since it then leaves the desktop. [tools/appdrive/present_mode.py](tools/appdrive/present_mode.py) measures the swap chain's present mode and present-to-screen time with PresentMon, which needs administrator rights: it asks for them with a UAC prompt, so it runs only with the owner at the PC.
