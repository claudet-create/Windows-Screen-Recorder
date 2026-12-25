/// Formats an `[r, g, b, a]` color as `#RRGGBB` (alpha dropped).
pub fn accent_hex(rgba: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgba[0], rgba[1], rgba[2])
}

/// The Windows accent color, or `None` when it can't be read.
#[cfg(windows)]
pub fn system_accent() -> Option<String> {
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    let settings = UISettings::new().ok()?;
    let c = settings.GetColorValue(UIColorType::Accent).ok()?;
    Some(accent_hex([c.R, c.G, c.B, c.A]))
}

#[cfg(not(windows))]
pub fn system_accent() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_hex_formats_rgb_uppercase() {
        assert_eq!(accent_hex([0xE3, 0x00, 0x8C, 0xFF]), "#E3008C");
    }

    #[test]
    fn accent_hex_ignores_alpha() {
        assert_eq!(accent_hex([0x00, 0x67, 0xC0, 0x10]), "#0067C0");
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    Mica,
    Solid,
}

impl Backdrop {
    pub fn as_str(self) -> &'static str {
        match self {
            Backdrop::Mica => "mica",
            Backdrop::Solid => "solid",
        }
    }
}

/// Applies Mica on Windows 11. Anything else (Windows 10, failure) gets a solid background.
pub fn apply_backdrop(window: &tauri::WebviewWindow) -> Backdrop {
    #[cfg(windows)]
    {
        if window_vibrancy::apply_mica(window, None).is_ok() {
            return Backdrop::Mica;
        }
    }
    let _ = window;
    Backdrop::Solid
}
