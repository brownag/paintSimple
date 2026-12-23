//! The user32 types and constants the portable modules use, as plain
//! definitions with user32's names and values.

// User32's names keep upstream changes mergeable.
#![allow(clippy::upper_case_acronyms, non_camel_case_types)]

use std::ops::BitOr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SIZE {
    pub cx: i32,
    pub cy: i32,
}

/// An SDL window ID; 0 is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HWND(pub u32);

impl HWND {
    pub fn is_invalid(self) -> bool {
        self.0 == 0
    }
}

/// A virtual-key code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VIRTUAL_KEY(pub u16);

pub const VK_BACK: VIRTUAL_KEY = VIRTUAL_KEY(0x08);
pub const VK_TAB: VIRTUAL_KEY = VIRTUAL_KEY(0x09);
pub const VK_RETURN: VIRTUAL_KEY = VIRTUAL_KEY(0x0D);
pub const VK_SHIFT: VIRTUAL_KEY = VIRTUAL_KEY(0x10);
pub const VK_CONTROL: VIRTUAL_KEY = VIRTUAL_KEY(0x11);
pub const VK_MENU: VIRTUAL_KEY = VIRTUAL_KEY(0x12);
pub const VK_ESCAPE: VIRTUAL_KEY = VIRTUAL_KEY(0x1B);
pub const VK_SPACE: VIRTUAL_KEY = VIRTUAL_KEY(0x20);
pub const VK_PRIOR: VIRTUAL_KEY = VIRTUAL_KEY(0x21);
pub const VK_NEXT: VIRTUAL_KEY = VIRTUAL_KEY(0x22);
pub const VK_END: VIRTUAL_KEY = VIRTUAL_KEY(0x23);
pub const VK_HOME: VIRTUAL_KEY = VIRTUAL_KEY(0x24);
pub const VK_LEFT: VIRTUAL_KEY = VIRTUAL_KEY(0x25);
pub const VK_UP: VIRTUAL_KEY = VIRTUAL_KEY(0x26);
pub const VK_RIGHT: VIRTUAL_KEY = VIRTUAL_KEY(0x27);
pub const VK_DOWN: VIRTUAL_KEY = VIRTUAL_KEY(0x28);
pub const VK_INSERT: VIRTUAL_KEY = VIRTUAL_KEY(0x2D);
pub const VK_DELETE: VIRTUAL_KEY = VIRTUAL_KEY(0x2E);
pub const VK_ADD: VIRTUAL_KEY = VIRTUAL_KEY(0x6B);
pub const VK_SUBTRACT: VIRTUAL_KEY = VIRTUAL_KEY(0x6D);
pub const VK_F4: VIRTUAL_KEY = VIRTUAL_KEY(0x73);
pub const VK_F10: VIRTUAL_KEY = VIRTUAL_KEY(0x79);
pub const VK_F11: VIRTUAL_KEY = VIRTUAL_KEY(0x7A);
pub const VK_OEM_PLUS: VIRTUAL_KEY = VIRTUAL_KEY(0xBB);
pub const VK_OEM_COMMA: VIRTUAL_KEY = VIRTUAL_KEY(0xBC);
pub const VK_OEM_MINUS: VIRTUAL_KEY = VIRTUAL_KEY(0xBD);
pub const VK_OEM_PERIOD: VIRTUAL_KEY = VIRTUAL_KEY(0xBE);
pub const VK_OEM_4: VIRTUAL_KEY = VIRTUAL_KEY(0xDB);
pub const VK_OEM_6: VIRTUAL_KEY = VIRTUAL_KEY(0xDD);

/// `DrawText`'s format flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DRAW_TEXT_FORMAT(pub u32);

impl DRAW_TEXT_FORMAT {
    /// Whether every flag of `other` is set.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for DRAW_TEXT_FORMAT {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

pub const DT_LEFT: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(0);
pub const DT_CENTER: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(1);
pub const DT_RIGHT: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(2);
pub const DT_VCENTER: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(4);
pub const DT_WORDBREAK: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(0x10);
pub const DT_SINGLELINE: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(0x20);
pub const DT_NOCLIP: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(0x100);
pub const DT_NOPREFIX: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(0x800);
pub const DT_END_ELLIPSIS: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(0x8000);

// What a window's hit test answers.
pub const HTNOWHERE: u32 = 0;
pub const HTCLIENT: u32 = 1;
pub const HTCAPTION: u32 = 2;
pub const HTSYSMENU: u32 = 3;
pub const HTMINBUTTON: u32 = 8;
pub const HTMAXBUTTON: u32 = 9;
pub const HTLEFT: u32 = 10;
pub const HTRIGHT: u32 = 11;
pub const HTTOP: u32 = 12;
pub const HTTOPLEFT: u32 = 13;
pub const HTTOPRIGHT: u32 = 14;
pub const HTBOTTOM: u32 = 15;
pub const HTBOTTOMLEFT: u32 = 16;
pub const HTBOTTOMRIGHT: u32 = 17;
pub const HTCLOSE: u32 = 20;
