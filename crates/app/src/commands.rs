//! Every menu command, the menu bar's contents and the keyboard
//! shortcuts. The menu bar draws [`MENUS`]; a click on an item, its
//! mnemonic or its shortcut all end in `ui::run_command`.
//!
//! Labels, shortcuts and status-bar descriptions are jspaint's
//! (`src/menus.js`, MIT; see THIRD-PARTY-NOTICES.md), less the items
//! PLAN.md removes; the Extras menu holds what this program adds.

use crate::shared::ThemeId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    // File.
    New,
    Open,
    Save,
    SaveAs,
    /// The recent file at this index of the list, newest first.
    Recent(usize),
    Exit,
    // Edit.
    Undo,
    Repeat,
    History,
    Cut,
    Copy,
    Paste,
    ClearSelection,
    SelectAll,
    CopyTo,
    PasteFrom,
    // View.
    ToolBox,
    ColorBox,
    ColorBoxInToolBox,
    StatusBar,
    TextToolbar,
    ZoomNormal,
    ZoomLarge,
    ZoomToWindow,
    ZoomCustom,
    ShowGrid,
    ShowThumbnail,
    ViewBitmap,
    Fullscreen,
    // Image.
    FlipRotate,
    StretchSkew,
    InvertColors,
    Attributes,
    ClearImage,
    DrawOpaque,
    // Colors.
    EditColors,
    GetColors,
    SaveColors,
    BlendTransparency,
    // Extras.
    Theme(ThemeId),
    ThemeBlank,
    About,
    // Keyboard only: jspaint's Ctrl+, and Ctrl+., and Ctrl+[ and Ctrl+].
    RotateLeft,
    RotateRight,
    // Keyboard only: Ctrl+= (or Ctrl++) and Ctrl+-, as in browsers, and
    // the keypad's + and -, with or without Ctrl: one step of
    // Ctrl+wheel's zoom ladder about the view's middle.
    ZoomIn,
    ZoomOut,
}

/// One entry of a menu.
#[derive(Clone, Copy, Debug)]
pub enum Item {
    /// `label` marks its mnemonic with `&`; `shortcut` is shown at the
    /// right; `description` goes in the status bar while the item is
    /// highlighted.
    Command {
        label: &'static str,
        shortcut: &'static str,
        command: Command,
        description: &'static str,
    },
    Submenu {
        label: &'static str,
        items: &'static [Item],
        description: &'static str,
    },
    Separator,
    /// The recent files, one item each, followed by a separator; nothing
    /// while the list is empty (Paint 98's File menu).
    RecentFiles,
}

const fn cmd(label: &'static str, shortcut: &'static str, command: Command, description: &'static str) -> Item {
    Item::Command { label, shortcut, command, description }
}

pub const RECENT_DESCRIPTION: &str = "Opens this image.";

const FILE: &[Item] = &[
    cmd("&New", "Ctrl+N", Command::New, "Creates new image."),
    cmd("&Open...", "Ctrl+O", Command::Open, "Opens an existing image."),
    cmd("&Save", "Ctrl+S", Command::Save, "Saves current image."),
    cmd("Save &As...", "Ctrl+Shift+S", Command::SaveAs, "Saves a copy of current image with a new name."),
    Item::Separator,
    Item::RecentFiles,
    cmd("E&xit", "Alt+F4", Command::Exit, "Quits Paint."),
];

const EDIT: &[Item] = &[
    cmd("&Undo", "Ctrl+Z", Command::Undo, "Undoes last action."),
    cmd("&Repeat", "F4", Command::Repeat, "Redoes previously undone action."),
    cmd(
        "&History",
        "Ctrl+Shift+Y",
        Command::History,
        "Shows document history and lets you navigate to states not accessible with Undo or Repeat.",
    ),
    Item::Separator,
    cmd("Cu&t", "Ctrl+X", Command::Cut, "Cuts selection and puts it in the Clipboard."),
    cmd("&Copy", "Ctrl+C", Command::Copy, "Copies selection and puts it in the Clipboard."),
    cmd("&Paste", "Ctrl+V", Command::Paste, "Inserts contents of the Clipboard."),
    cmd("C&lear Selection", "Del", Command::ClearSelection, "Deletes selection."),
    cmd("Select &All", "Ctrl+A", Command::SelectAll, "Selects everything."),
    Item::Separator,
    cmd("C&opy To...", "", Command::CopyTo, "Saves selection to a new file."),
    cmd("Paste &From...", "", Command::PasteFrom, "Pastes file into the selection."),
];

const ZOOM: &[Item] = &[
    cmd("&Normal Size", "Ctrl+PgUp", Command::ZoomNormal, "Zooms image to 100%."),
    cmd("&Large Size", "Ctrl+PgDn", Command::ZoomLarge, "Zooms image to 400%."),
    cmd("Zoom To &Window", "", Command::ZoomToWindow, "Zooms image to fit within the view."),
    cmd("C&ustom...", "", Command::ZoomCustom, "Zooms image."),
    Item::Separator,
    cmd("Show &Grid", "Ctrl+G", Command::ShowGrid, "Shows or hides grid."),
    cmd("Show T&humbnail", "", Command::ShowThumbnail, "Shows or hides thumbnail view of image."),
];

const VIEW: &[Item] = &[
    cmd("&Tool Box", "Ctrl+T", Command::ToolBox, "Shows or hides tool box."),
    cmd("&Color Box", "Ctrl+L", Command::ColorBox, "Shows or hides color box."),
    cmd(
        "Color Bo&x in Tool Box",
        "",
        Command::ColorBoxInToolBox,
        "Puts color box under tool box, or back under image.",
    ),
    cmd("&Status Bar", "", Command::StatusBar, "Shows or hides status bar."),
    cmd("T&ext Toolbar", "", Command::TextToolbar, "Shows or hides text toolbar."),
    Item::Separator,
    Item::Submenu { label: "&Zoom", items: ZOOM, description: "Zooms image." },
    cmd("Fullscreen &Image", "Ctrl+F", Command::ViewBitmap, "Makes image take up the entire screen."),
    cmd("&Fullscreen Paint", "F11", Command::Fullscreen, "Makes paintSimple take up the entire screen."),
];

const IMAGE: &[Item] = &[
    cmd("&Flip/Rotate...", "Ctrl+R", Command::FlipRotate, "Flips or rotates image or selection."),
    cmd("&Stretch/Skew...", "Ctrl+W", Command::StretchSkew, "Stretches or skews image or selection."),
    cmd("&Invert Colors", "Ctrl+I", Command::InvertColors, "Inverts colors of image or selection."),
    cmd("&Attributes...", "Ctrl+E", Command::Attributes, "Changes attributes of image."),
    cmd("&Clear Image", "Ctrl+Shift+N", Command::ClearImage, "Fills image with blank color."),
    cmd("&Draw Opaque", "", Command::DrawOpaque, "Makes current selection either opaque or transparent."),
];

const COLORS: &[Item] = &[
    cmd("&Edit Colors...", "", Command::EditColors, "Creates new color."),
    cmd("&Get Colors...", "", Command::GetColors, "Uses previously saved palette of colors."),
    cmd("&Save Colors...", "", Command::SaveColors, "Saves current palette of colors to a file."),
    Item::Separator,
    cmd(
        "&Blend Transparency",
        "",
        Command::BlendTransparency,
        "Lays translucent colors over image instead of replacing it.",
    ),
];

const THEMES: &[Item] = &[
    cmd("&Classic Light", "", Command::Theme(ThemeId::ClassicLight), "Appearance of MS Paint from Windows 98."),
    cmd("Classic &Dark", "", Command::Theme(ThemeId::ClassicDark), "Appearance of MS Paint from Windows 98, but dark."),
    cmd("&Occult", "", Command::Theme(ThemeId::Occult), "Starts the ritual."),
    Item::Separator,
    cmd(
        "&Blank Image in Theme Color",
        "",
        Command::ThemeBlank,
        "Makes new and cleared images white, black or red to match the theme.",
    ),
];

const EXTRAS: &[Item] = &[
    Item::Submenu { label: "&Themes", items: THEMES, description: "Changes how paintSimple looks." },
    Item::Separator,
    cmd("A&bout paintSimple", "", Command::About, "Displays information about paintSimple."),
];

/// The menu bar, left to right.
pub const MENUS: &[(&str, &[Item])] =
    &[("&File", FILE), ("&Edit", EDIT), ("&View", VIEW), ("&Image", IMAGE), ("&Colors", COLORS), ("E&xtras", EXTRAS)];

/// Whether an item is greyed and whether it shows a check mark or (for a
/// theme) a radio dot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub enabled: bool,
    pub checked: bool,
}

/// The mnemonic of a label: the character after its `&`, lower-cased.
pub fn mnemonic(label: &str) -> Option<char> {
    let mut it = label.chars();
    while let Some(c) = it.next() {
        if c == '&' {
            return it.next().filter(|&c| c != '&').map(|c| c.to_ascii_lowercase());
        }
    }
    None
}

/// The modifier keys held with a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

const VK_BACK: u16 = 0x08;
const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;
const VK_INSERT: u16 = 0x2D;
const VK_DELETE: u16 = 0x2E;
const VK_F4: u16 = 0x73;
const VK_F11: u16 = 0x7A;
const VK_ADD: u16 = 0x6B;
const VK_SUBTRACT: u16 = 0x6D;
/// The key with + on it, whatever the layout: = and + on a US keyboard.
const VK_OEM_PLUS: u16 = 0xBB;
const VK_OEM_MINUS: u16 = 0xBD;
const VK_OEM_COMMA: u16 = 0xBC;
const VK_OEM_PERIOD: u16 = 0xBE;
const VK_OEM_4: u16 = 0xDB;
const VK_OEM_6: u16 = 0xDD;

/// The command a key with modifiers runs, if any (research/jspaint-map.md
/// section 2.3). Keys a text box or a floating selection takes for itself
/// (Delete, arrows, Ctrl+A in a text box) are decided by the caller first.
pub fn accelerator(vk: u16, m: KeyMods) -> Option<Command> {
    let letter = |c: u8| vk == u16::from(c);
    Some(match (m.ctrl, m.shift, m.alt) {
        (true, false, false) => match vk {
            _ if letter(b'N') => Command::New,
            _ if letter(b'O') => Command::Open,
            _ if letter(b'S') => Command::Save,
            _ if letter(b'Z') => Command::Undo,
            _ if letter(b'Y') => Command::Repeat,
            _ if letter(b'X') => Command::Cut,
            _ if letter(b'C') => Command::Copy,
            _ if letter(b'V') => Command::Paste,
            _ if letter(b'A') => Command::SelectAll,
            _ if letter(b'T') => Command::ToolBox,
            _ if letter(b'L') => Command::ColorBox,
            _ if letter(b'G') => Command::ShowGrid,
            _ if letter(b'F') => Command::ViewBitmap,
            _ if letter(b'R') => Command::FlipRotate,
            _ if letter(b'W') => Command::StretchSkew,
            _ if letter(b'I') => Command::InvertColors,
            _ if letter(b'E') => Command::Attributes,
            VK_PRIOR => Command::ZoomNormal,
            VK_NEXT => Command::ZoomLarge,
            VK_INSERT => Command::Copy,
            VK_OEM_COMMA | VK_OEM_4 => Command::RotateLeft,
            VK_OEM_PERIOD | VK_OEM_6 => Command::RotateRight,
            VK_OEM_PLUS | VK_ADD => Command::ZoomIn,
            VK_OEM_MINUS | VK_SUBTRACT => Command::ZoomOut,
            _ => return None,
        },
        (true, true, false) => match vk {
            // Ctrl++ where + is Shift+=.
            VK_OEM_PLUS => Command::ZoomIn,
            _ if letter(b'S') => Command::SaveAs,
            _ if letter(b'Z') => Command::Repeat,
            _ if letter(b'Y') => Command::History,
            _ if letter(b'N') => Command::ClearImage,
            _ => return None,
        },
        (false, true, false) => match vk {
            VK_DELETE => Command::Cut,
            VK_INSERT => Command::Paste,
            _ => return None,
        },
        (false, false, false) => match vk {
            VK_ADD => Command::ZoomIn,
            VK_SUBTRACT => Command::ZoomOut,
            VK_F4 => Command::Repeat,
            VK_F11 => Command::Fullscreen,
            _ => return None,
        },
        (false, false, true) => match vk {
            VK_BACK => Command::Undo,
            _ => return None,
        },
        _ => return None,
    })
}

/// Every item of every menu with its menu's name; a submenu's items
/// come before the submenu.
#[cfg(test)]
pub fn all_items() -> Vec<(&'static str, Item)> {
    fn walk(path: &'static str, items: &'static [Item], out: &mut Vec<(&'static str, Item)>) {
        for &it in items {
            if let Item::Submenu { items, .. } = it {
                walk(path, items, out);
            }
            out.push((path, it));
        }
    }
    let mut out = Vec::new();
    for &(name, items) in MENUS {
        walk(name, items, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_mnemonic_is_unique_in_its_menu() {
        fn check(items: &[Item]) {
            let mut seen = std::collections::HashSet::new();
            for it in items {
                let label = match *it {
                    Item::Command { label, .. } | Item::Submenu { label, .. } => label,
                    _ => continue,
                };
                let m = mnemonic(label).unwrap_or_else(|| panic!("{label} has no mnemonic"));
                assert!(seen.insert(m), "{label}: '{m}' is taken");
                if let Item::Submenu { items, .. } = *it {
                    check(items);
                }
            }
        }
        let mut bar = std::collections::HashSet::new();
        for &(name, items) in MENUS {
            assert!(bar.insert(mnemonic(name).unwrap()), "{name}");
            check(items);
        }
    }

    /// A shortcut shown in a menu runs that item's command.
    #[test]
    fn shown_shortcuts_are_accelerators() {
        let key = |name: &str| -> u16 {
            match name {
                "PgUp" => VK_PRIOR,
                "PgDn" => VK_NEXT,
                "Del" => VK_DELETE,
                "F4" => VK_F4,
                "F11" => VK_F11,
                s if s.len() == 1 => u16::from(s.as_bytes()[0]),
                s => panic!("unknown key {s}"),
            }
        };
        for (_, it) in all_items() {
            let Item::Command { shortcut, command, .. } = it else { continue };
            // Delete belongs to the selection and the text box; Alt+F4 to
            // the window.
            if shortcut.is_empty() || shortcut == "Del" || shortcut == "Alt+F4" {
                continue;
            }
            let mut m = KeyMods::default();
            let mut parts: Vec<&str> = shortcut.split('+').collect();
            let k = parts.pop().unwrap();
            for p in parts {
                match p {
                    "Ctrl" => m.ctrl = true,
                    "Shift" => m.shift = true,
                    "Alt" => m.alt = true,
                    _ => panic!("{shortcut}"),
                }
            }
            assert_eq!(accelerator(key(k), m), Some(command), "{shortcut}");
        }
    }

    #[test]
    fn ctrl_plus_and_minus_zoom() {
        let ctrl = KeyMods { ctrl: true, ..KeyMods::default() };
        let ctrl_shift = KeyMods { shift: true, ..ctrl };
        assert_eq!(accelerator(VK_OEM_PLUS, ctrl), Some(Command::ZoomIn));
        assert_eq!(accelerator(VK_OEM_PLUS, ctrl_shift), Some(Command::ZoomIn));
        assert_eq!(accelerator(VK_ADD, ctrl), Some(Command::ZoomIn));
        assert_eq!(accelerator(VK_OEM_MINUS, ctrl), Some(Command::ZoomOut));
        assert_eq!(accelerator(VK_SUBTRACT, ctrl), Some(Command::ZoomOut));
        // Without Ctrl the keypad's zoom too; the main row's size the
        // brush, as the editor's keys.
        assert_eq!(accelerator(VK_ADD, KeyMods::default()), Some(Command::ZoomIn));
        assert_eq!(accelerator(VK_SUBTRACT, KeyMods::default()), Some(Command::ZoomOut));
        assert_eq!(accelerator(VK_OEM_PLUS, KeyMods::default()), None);
        assert_eq!(accelerator(VK_OEM_MINUS, KeyMods::default()), None);
    }

    #[test]
    fn mnemonics() {
        assert_eq!(mnemonic("Save &As..."), Some('a'));
        assert_eq!(mnemonic("E&xit"), Some('x'));
        assert_eq!(mnemonic("No mnemonic"), None);
        assert_eq!(mnemonic("A && B"), None);
    }
}
