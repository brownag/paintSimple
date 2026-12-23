//! The themes.

/// The three themes kept from jspaint (research/jspaint-map.md section 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ThemeId {
    ClassicLight = 0,
    ClassicDark = 1,
    Occult = 2,
}

impl ThemeId {
    pub const ALL: [ThemeId; 3] = [ThemeId::ClassicLight, ThemeId::ClassicDark, ThemeId::Occult];

    pub fn theme(self) -> &'static Theme {
        match self {
            ThemeId::ClassicLight => &CLASSIC_LIGHT,
            ThemeId::ClassicDark => &CLASSIC_DARK,
            ThemeId::Occult => &OCCULT,
        }
    }

    /// The name settings store it under.
    pub fn key(self) -> &'static str {
        match self {
            ThemeId::ClassicLight => "classic-light",
            ThemeId::ClassicDark => "classic-dark",
            ThemeId::Occult => "occult",
        }
    }

    pub fn from_key(key: &str) -> Option<ThemeId> {
        Self::ALL.into_iter().find(|t| t.key() == key)
    }
}

/// Which tool-icon art a theme draws (jspaint's `images/classic`,
/// `images/dark` and `images/occult`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icons {
    Classic,
    /// The classic icons in grey.
    Dark,
    /// Classic art with an eyeball magnifier and a cauldron fill bucket.
    Occult,
}

/// Colours named after the Windows system colours that jspaint's schemes
/// use, as `0xAARRGGBB`.
#[derive(Clone, Copy, Debug)]
#[expect(dead_code, reason = "InfoWindow, InfoText, Scrollbar and HotTrackingColor are kept with the scheme")]
pub struct Theme {
    /// ButtonFace.
    pub face: u32,
    /// ButtonHilight.
    pub hilight: u32,
    /// ButtonLight.
    pub light: u32,
    /// ButtonShadow.
    pub shadow: u32,
    /// ButtonDkShadow.
    pub dk_shadow: u32,
    /// ButtonText.
    pub text: u32,
    /// GrayText: disabled items.
    pub gray_text: u32,
    /// AppWorkspace: around the picture.
    pub workspace: u32,
    /// The canvas's resize handles, which stand on the workspace: Classic
    /// Light's is its highlight, as jspaint draws them (`--Hilight`); the
    /// dark themes' are white, which shows on their dark workspaces.
    pub canvas_handles: u32,
    /// Window and WindowText: edit boxes and list boxes.
    pub window: u32,
    pub window_text: u32,
    /// Hilight and HilightText: a chosen item's background (a menu item,
    /// the options box) and what is drawn over it.
    pub selection: u32,
    pub selection_text: u32,
    /// Menu and MenuText.
    pub menu: u32,
    pub menu_text: u32,
    /// ActiveTitle to GradientActiveTitle, left to right, and TitleText.
    pub active_title: u32,
    pub active_title_gradient: u32,
    pub title_text: u32,
    /// InactiveTitle, GradientInactiveTitle and InactiveTitleText.
    pub inactive_title: u32,
    pub inactive_title_gradient: u32,
    pub inactive_title_text: u32,
    /// InfoWindow and InfoText, a tooltip's colours. Kept with the
    /// scheme: the app shows no tooltips.
    pub info: u32,
    pub info_text: u32,
    /// Scrollbar. Kept with the scheme: the scroll bars' track is the
    /// ButtonHilight and ButtonFace dither, as Windows 98 draws it.
    pub scrollbar: u32,
    /// ActiveBorder and InactiveBorder: the window frame.
    pub active_border: u32,
    pub inactive_border: u32,
    /// HotTrackingColor. Kept with the scheme: nothing hot-tracks.
    pub hot_tracking: u32,
    /// Background: the desktop, which View > View Bitmap shows around
    /// the picture.
    pub background: u32,
    pub icons: Icons,
}

pub const CLASSIC_LIGHT: Theme = Theme {
    face: 0xFFC0_C0C0,
    hilight: 0xFFFF_FFFF,
    light: 0xFFDF_DFDF,
    shadow: 0xFF80_8080,
    dk_shadow: 0xFF00_0000,
    text: 0xFF00_0000,
    gray_text: 0xFF80_8080,
    workspace: 0xFF80_8080,
    canvas_handles: 0xFF00_0080,
    window: 0xFFFF_FFFF,
    window_text: 0xFF00_0000,
    selection: 0xFF00_0080,
    selection_text: 0xFFFF_FFFF,
    menu: 0xFFC0_C0C0,
    menu_text: 0xFF00_0000,
    active_title: 0xFF00_0080,
    active_title_gradient: 0xFF10_84D0,
    title_text: 0xFFFF_FFFF,
    inactive_title: 0xFF80_8080,
    inactive_title_gradient: 0xFFB5_B5B5,
    inactive_title_text: 0xFFC0_C0C0,
    info: 0xFFFF_FFE1,
    info_text: 0xFF00_0000,
    scrollbar: 0xFFC0_C0C0,
    active_border: 0xFFC0_C0C0,
    inactive_border: 0xFFC0_C0C0,
    hot_tracking: 0xFF00_00FF,
    background: 0xFF00_8080,
    icons: Icons::Classic,
};

/// "Vista-esque Midnight Green" by tpenguinltg (CC BY-SA 3.0), as jspaint
/// ships it, except GrayText: the scheme's equals ButtonFace, which hides
/// disabled text, so it is a grey between ButtonFace and ButtonHilight.
pub const CLASSIC_DARK: Theme = Theme {
    face: 0xFF20_2020,
    hilight: 0xFF80_8080,
    light: 0xFF20_2020,
    shadow: 0xFF15_1515,
    dk_shadow: 0xFF00_0000,
    text: 0xFFFF_FFFF,
    gray_text: 0xFF60_6060,
    workspace: 0xFF15_1515,
    canvas_handles: 0xFFFF_FFFF,
    window: 0xFF00_0000,
    window_text: 0xFFFF_FFFF,
    selection: 0xFF20_802C,
    selection_text: 0xFFFF_FFFF,
    menu: 0xFF20_2020,
    menu_text: 0xFFFF_FFFF,
    active_title: 0xFF12_5B1E,
    active_title_gradient: 0xFF64_A83C,
    title_text: 0xFFFF_FFFF,
    inactive_title: 0xFF12_5B1E,
    inactive_title_gradient: 0xFF12_5B1E,
    inactive_title_text: 0xFFC0_C0C0,
    info: 0xFF00_1E00,
    info_text: 0xFFFF_FFFF,
    scrollbar: 0xFF80_8080,
    active_border: 0xFF20_2020,
    inactive_border: 0xFF20_2020,
    hot_tracking: 0xFF40_B440,
    background: 0xFF0F_2D1E,
    icons: Icons::Dark,
};

/// "Red Wine", as jspaint ships it for its Occult theme.
pub const OCCULT: Theme = Theme {
    face: 0xFF66_0C08,
    hilight: 0xFFC0_4038,
    light: 0xFF66_0C08,
    shadow: 0xFF43_0905,
    dk_shadow: 0xFF40_2020,
    text: 0xFFFF_FFFF,
    gray_text: 0xFFC0_4040,
    workspace: 0xFF43_0905,
    canvas_handles: 0xFFFF_FFFF,
    window: 0xFF40_0000,
    window_text: 0xFFFF_FFFF,
    selection: 0xFFC0_0000,
    selection_text: 0xFFFF_FFFF,
    menu: 0xFF66_0C08,
    menu_text: 0xFFFF_FFFF,
    active_title: 0xFF40_000C,
    active_title_gradient: 0xFFD9_0B00,
    title_text: 0xFFFF_FFFF,
    inactive_title: 0xFF00_0000,
    inactive_title_gradient: 0xFF86_0402,
    inactive_title_text: 0xFFEF_2C21,
    info: 0xFF40_0000,
    info_text: 0xFFFF_D9AD,
    scrollbar: 0xFFC0_4038,
    active_border: 0xFF66_0C08,
    inactive_border: 0xFF66_0C08,
    hot_tracking: 0xFFFF_0000,
    background: 0xFF93_0900,
    icons: Icons::Occult,
};

impl Theme {
    /// The colours the canvas view draws in this theme.
    pub fn view_colors(&self) -> paint_core::render::ViewColors {
        paint_core::render::ViewColors { workspace: self.workspace, canvas_handles: self.canvas_handles }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The canvas's handles stand out from the workspace in every theme:
    /// their brightness (Rec. 601 weights, 0 to 255) differs by at least
    /// 96, which Classic Light's navy on grey passes and navy on Classic
    /// Dark's near-black would not.
    #[test]
    fn canvas_handles_show_on_the_workspace() {
        let lum =
            |c: u32| 0.299 * f64::from(c >> 16 & 0xFF) + 0.587 * f64::from(c >> 8 & 0xFF) + 0.114 * f64::from(c & 0xFF);
        for id in ThemeId::ALL {
            let t = id.theme();
            let d = (lum(t.canvas_handles) - lum(t.workspace)).abs();
            assert!(d >= 96.0, "{id:?}: handles {:08X} on {:08X} differ by {d:.0}", t.canvas_handles, t.workspace);
        }
    }
}
