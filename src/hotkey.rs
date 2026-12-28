use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub vk: u32,
}

impl Hotkey {
    /// Default hotkey: Shift + Z
    pub const DEFAULT: Self = Self {
        modifiers: MOD_SHIFT.0,
        vk: b'Z' as u32,
    };

    /// Modifiers including MOD_NOREPEAT so holding the key won't rapidly toggle.
    pub fn register_modifiers(self) -> HOT_KEY_MODIFIERS {
        HOT_KEY_MODIFIERS(self.modifiers | MOD_NOREPEAT.0)
    }

    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut modifiers = 0u32;
        let mut vk: Option<u32> = None;

        for raw_part in spec.split('+') {
            let part = raw_part.trim();
            if part.is_empty() {
                continue;
            }
            let lower = part.to_ascii_lowercase();
            match lower.as_str() {
                "shift" => modifiers |= MOD_SHIFT.0,
                "ctrl" | "control" => modifiers |= MOD_CONTROL.0,
                "alt" => modifiers |= MOD_ALT.0,
                "win" | "super" | "meta" => modifiers |= MOD_WIN.0,
                _ => {
                    if vk.is_some() {
                        return Err(format!("multiple keys specified in hotkey '{spec}'"));
                    }
                    vk = Some(parse_vk(&lower).ok_or_else(|| {
                        format!("unsupported key '{part}' in hotkey '{spec}'")
                    })?);
                }
            }
        }

        let vk = vk.ok_or_else(|| format!("no key specified in hotkey '{spec}'"))?;
        Ok(Self { modifiers, vk })
    }

    pub fn display(self) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(5);
        if self.modifiers & MOD_CONTROL.0 != 0 {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers & MOD_ALT.0 != 0 {
            parts.push("Alt".to_string());
        }
        if self.modifiers & MOD_SHIFT.0 != 0 {
            parts.push("Shift".to_string());
        }
        if self.modifiers & MOD_WIN.0 != 0 {
            parts.push("Win".to_string());
        }
        parts.push(vk_display(self.vk));
        parts.join("+")
    }
}

fn parse_vk(key: &str) -> Option<u32> {
    if key.len() == 1 {
        let b = key.as_bytes()[0];
        if b.is_ascii_alphabetic() {
            return Some(b.to_ascii_uppercase() as u32);
        }
        if b.is_ascii_digit() {
            return Some(b as u32);
        }
    }

    if let Some(num) = key.strip_prefix('f') {
        if let Ok(n) = num.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + (n - 1));
            }
        }
    }

    match key {
        "space" => Some(0x20),
        "tab" => Some(0x09),
        "enter" | "return" => Some(0x0D),
        "esc" | "escape" => Some(0x1B),
        "backspace" | "back" => Some(0x08),
        "pause" => Some(0x13),
        "capslock" => Some(0x14),
        "scrolllock" => Some(0x91),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "end" => Some(0x23),
        "home" => Some(0x24),
        "left" => Some(0x25),
        "up" => Some(0x26),
        "right" => Some(0x27),
        "down" => Some(0x28),
        "insert" | "ins" => Some(0x2D),
        "delete" | "del" => Some(0x2E),
        "grave" | "tilde" | "`" => Some(0xC0),
        "minus" | "-" => Some(0xBD),
        "equals" | "=" => Some(0xBB),
        "[" | "lbracket" => Some(0xDB),
        "]" | "rbracket" => Some(0xDD),
        "\\" | "backslash" => Some(0xDC),
        ";" | "semicolon" => Some(0xBA),
        "'" | "quote" => Some(0xDE),
        "," | "comma" => Some(0xBC),
        "." | "period" => Some(0xBE),
        "/" | "slash" => Some(0xBF),
        _ => None,
    }
}

fn vk_display(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x20 => "Space".to_string(),
        0x09 => "Tab".to_string(),
        0x0D => "Enter".to_string(),
        0x1B => "Esc".to_string(),
        0x08 => "Backspace".to_string(),
        0x13 => "Pause".to_string(),
        0x14 => "CapsLock".to_string(),
        0x91 => "ScrollLock".to_string(),
        0x21 => "PageUp".to_string(),
        0x22 => "PageDown".to_string(),
        0x23 => "End".to_string(),
        0x24 => "Home".to_string(),
        0x25 => "Left".to_string(),
        0x26 => "Up".to_string(),
        0x27 => "Right".to_string(),
        0x28 => "Down".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0xC0 => "`".to_string(),
        0xBD => "-".to_string(),
        0xBB => "=".to_string(),
        _ => format!("0x{vk:02X}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_shift_z() {
        let hk = Hotkey::parse("shift+z").unwrap();
        assert_eq!(hk, Hotkey::DEFAULT);
        assert_eq!(hk.display(), "Shift+Z");
    }

    #[test]
    fn parses_multi_modifiers_and_function_keys() {
        let hk = Hotkey::parse("Ctrl + Alt + F9").unwrap();
        assert_eq!(hk.modifiers, MOD_CONTROL.0 | MOD_ALT.0);
        assert_eq!(hk.vk, 0x78);
        assert_eq!(hk.display(), "Ctrl+Alt+F9");
    }

    #[test]
    fn rejects_invalid_specs() {
        assert!(Hotkey::parse("shift+").is_err());
        assert!(Hotkey::parse("shift+z+x").is_err());
        assert!(Hotkey::parse("shift+unknownkey").is_err());
    }
}
