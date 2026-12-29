use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    modifiers: u32,
    vk: u32,
}

/// Canonical key table: (accepted lowercase aliases, display label, canonical CLI arg token, VK code)
const NAMED_KEYS: &[(&[&str], &str, &str, u32)] = &[
    (&["space"], "Space", "space", 0x20),
    (&["tab"], "Tab", "tab", 0x09),
    (&["enter", "return"], "Enter", "enter", 0x0D),
    (&["esc", "escape"], "Esc", "esc", 0x1B),
    (&["backspace", "back"], "Backspace", "backspace", 0x08),
    (&["pause"], "Pause", "pause", 0x13),
    (&["capslock"], "CapsLock", "capslock", 0x14),
    (&["scrolllock"], "ScrollLock", "scrolllock", 0x91),
    (&["pageup", "pgup"], "PageUp", "pageup", 0x21),
    (&["pagedown", "pgdn"], "PageDown", "pagedown", 0x22),
    (&["end"], "End", "end", 0x23),
    (&["home"], "Home", "home", 0x24),
    (&["left"], "Left", "left", 0x25),
    (&["up"], "Up", "up", 0x26),
    (&["right"], "Right", "right", 0x27),
    (&["down"], "Down", "down", 0x28),
    (&["insert", "ins"], "Insert", "insert", 0x2D),
    (&["delete", "del"], "Delete", "delete", 0x2E),
    (&["grave", "tilde", "`"], "`", "grave", 0xC0),
    (&["minus", "-"], "-", "minus", 0xBD),
    (&["equals", "="], "=", "equals", 0xBB),
    (&["lbracket", "["], "[", "lbracket", 0xDB),
    (&["rbracket", "]"], "]", "rbracket", 0xDD),
    (&["backslash", "\\"], "\\", "backslash", 0xDC),
    (&["semicolon", ";"], ";", "semicolon", 0xBA),
    (&["quote", "'"], "'", "quote", 0xDE),
    (&["comma", ","], ",", "comma", 0xBC),
    (&["period", "."], ".", "period", 0xBE),
    (&["slash", "/"], "/", "slash", 0xBF),
];

impl Hotkey {
    /// Default hotkey: Shift + Z
    pub const DEFAULT: Self = Self {
        modifiers: MOD_SHIFT.0,
        vk: b'Z' as u32,
    };

    /// Modifiers including `MOD_NOREPEAT` so holding the key won't rapidly toggle.
    #[must_use]
    pub fn register_modifiers(self) -> HOT_KEY_MODIFIERS {
        HOT_KEY_MODIFIERS(self.modifiers | MOD_NOREPEAT.0)
    }

    #[must_use]
    pub fn vk(self) -> u32 {
        self.vk
    }

    pub fn parse(spec: &str) -> Result<Self, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Err("hotkey cannot be empty".to_string());
        }

        let mut modifiers = 0u32;
        let mut vk: Option<u32> = None;

        for raw_part in trimmed.split('+') {
            let part = raw_part.trim();
            if part.is_empty() {
                return Err(format!("empty segment in hotkey '{spec}'"));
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
                    vk =
                        Some(parse_vk(&lower).ok_or_else(|| {
                            format!("unsupported key '{part}' in hotkey '{spec}'")
                        })?);
                }
            }
        }

        let vk = vk.ok_or_else(|| format!("no key specified in hotkey '{spec}'"))?;
        if modifiers == 0 && !is_standalone_safe_vk(vk) {
            return Err(format!(
                "hotkey '{spec}' must include a modifier (Ctrl, Alt, Shift, or Win) unless using F1-F24, Pause, or ScrollLock"
            ));
        }

        Ok(Self { modifiers, vk })
    }

    /// Human-readable label for tooltips and menus (e.g. `Shift+Z`).
    #[must_use]
    pub fn display(self) -> String {
        self.format_parts(false)
    }

    /// Canonical ASCII CLI token that safely round-trips through `parse` with no quoting ambiguity
    /// (e.g. `shift+z`, `ctrl+alt+backslash`).
    #[must_use]
    pub fn to_arg(self) -> String {
        self.format_parts(true)
    }

    fn format_parts(self, cli: bool) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(5);
        if self.modifiers & MOD_CONTROL.0 != 0 {
            parts.push(if cli { "ctrl" } else { "Ctrl" }.to_string());
        }
        if self.modifiers & MOD_ALT.0 != 0 {
            parts.push(if cli { "alt" } else { "Alt" }.to_string());
        }
        if self.modifiers & MOD_SHIFT.0 != 0 {
            parts.push(if cli { "shift" } else { "Shift" }.to_string());
        }
        if self.modifiers & MOD_WIN.0 != 0 {
            parts.push(if cli { "win" } else { "Win" }.to_string());
        }
        parts.push(if cli {
            vk_to_arg(self.vk)
        } else {
            vk_display(self.vk)
        });
        parts.join("+")
    }
}

/// RAII guard for a registered Win32 global hotkey.
/// Automatically calls `UnregisterHotKey` when dropped.
pub struct RegisteredHotkey {
    hwnd: HWND,
    id: i32,
}

impl RegisteredHotkey {
    pub fn register(hwnd: HWND, id: i32, hotkey: Hotkey) -> windows::core::Result<Self> {
        unsafe {
            RegisterHotKey(Some(hwnd), id, hotkey.register_modifiers(), hotkey.vk())?;
        }
        Ok(Self { hwnd, id })
    }
}

impl Drop for RegisteredHotkey {
    fn drop(&mut self) {
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), self.id);
        }
    }
}

fn is_standalone_safe_vk(vk: u32) -> bool {
    matches!(vk, 0x70..=0x87 | 0x13 | 0x91)
}

fn parse_vk(key: &str) -> Option<u32> {
    if key.len() == 1 {
        let b = key.as_bytes()[0];
        if b.is_ascii_alphabetic() {
            return Some(u32::from(b.to_ascii_uppercase()));
        }
        if b.is_ascii_digit() {
            return Some(u32::from(b));
        }
    }

    if let Some(num) = key.strip_prefix('f')
        && let Ok(n) = num.parse::<u32>()
        && (1..=24).contains(&n)
    {
        return Some(0x70 + (n - 1));
    }

    NAMED_KEYS
        .iter()
        .find(|(aliases, _, _, _)| aliases.contains(&key))
        .map(|(_, _, _, vk)| *vk)
}

fn vk_display(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        _ => NAMED_KEYS
            .iter()
            .find(|(_, _, _, code)| *code == vk)
            .map_or_else(
                || format!("0x{vk:02X}"),
                |(_, label, _, _)| (*label).to_string(),
            ),
    }
}

fn vk_to_arg(vk: u32) -> String {
    match vk {
        0x30..=0x39 => (vk as u8 as char).to_string(),
        0x41..=0x5A => (vk as u8 as char).to_ascii_lowercase().to_string(),
        0x70..=0x87 => format!("f{}", vk - 0x70 + 1),
        _ => NAMED_KEYS
            .iter()
            .find(|(_, _, _, code)| *code == vk)
            .map_or_else(
                || format!("0x{vk:02X}"),
                |(_, _, arg, _)| (*arg).to_string(),
            ),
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
        assert_eq!(hk.to_arg(), "shift+z");
    }

    #[test]
    fn parses_multi_modifiers_and_function_keys() {
        let hk = Hotkey::parse("Ctrl + Alt + F9").unwrap();
        assert_eq!(hk.modifiers, MOD_CONTROL.0 | MOD_ALT.0);
        assert_eq!(hk.vk, 0x78);
        assert_eq!(hk.display(), "Ctrl+Alt+F9");
        assert_eq!(hk.to_arg(), "ctrl+alt+f9");
    }

    #[test]
    fn allows_standalone_function_and_lock_keys() {
        assert_eq!(Hotkey::parse("F12").unwrap().display(), "F12");
        assert_eq!(Hotkey::parse("pause").unwrap().display(), "Pause");
        assert_eq!(Hotkey::parse("scrolllock").unwrap().display(), "ScrollLock");
    }

    #[test]
    fn roundtrips_all_named_keys_and_punctuation() {
        for &(aliases, label, arg, vk) in NAMED_KEYS {
            for &alias in aliases {
                let spec = format!("shift+{alias}");
                let hk = Hotkey::parse(&spec).unwrap();
                assert_eq!(hk.vk(), vk);
                assert_eq!(hk.display(), format!("Shift+{label}"));
                assert_eq!(hk.to_arg(), format!("shift+{arg}"));
                assert_eq!(Hotkey::parse(&hk.to_arg()).unwrap(), hk);
            }
        }
    }

    #[test]
    fn rejects_invalid_and_unsafe_specs() {
        assert!(Hotkey::parse("").is_err());
        assert!(Hotkey::parse("shift+").is_err());
        assert!(Hotkey::parse("+++shift+++z+++").is_err());
        assert!(Hotkey::parse("shift+z+x").is_err());
        assert!(Hotkey::parse("shift+unknownkey").is_err());
        assert!(Hotkey::parse("a").is_err());
        assert!(Hotkey::parse("enter").is_err());
    }
}
