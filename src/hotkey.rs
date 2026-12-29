use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HotkeyMode {
    #[default]
    Toggle,
    PushToTalk,
}

impl HotkeyMode {
    #[must_use]
    pub const fn to_ini(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::PushToTalk => "ptt",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "toggle" => Some(Self::Toggle),
            "ptt" | "push-to-talk" | "pushtotalk" | "push_to_talk" => Some(Self::PushToTalk),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    modifiers: u32,
    vk: u32,
}

/// Canonical key table: (accepted lowercase aliases, display label, canonical CLI/INI token, VK code)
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
    // Side-specific standalone modifier keys (popular for PTT & single-key toggle)
    (&["lshift", "leftshift"], "LShift", "lshift", 0xA0),
    (&["rshift", "rightshift"], "RShift", "rshift", 0xA1),
    (&["lctrl", "leftctrl", "lcontrol"], "LCtrl", "lctrl", 0xA2),
    (&["rctrl", "rightctrl", "rcontrol"], "RCtrl", "rctrl", 0xA3),
    (&["lalt", "leftalt", "lmenu"], "LAlt", "lalt", 0xA4),
    (&["ralt", "rightalt", "rmenu"], "RAlt", "ralt", 0xA5),
    // Mouse side & middle buttons
    (&["mouse3", "mbutton", "mb3"], "Mouse3", "mouse3", 0x04),
    (&["mouse4", "xbutton1", "mb4"], "Mouse4", "mouse4", 0x05),
    (&["mouse5", "xbutton2", "mb5"], "Mouse5", "mouse5", 0x06),
    // Numpad keys
    (&["num0", "numpad0"], "Num0", "num0", 0x60),
    (&["num1", "numpad1"], "Num1", "num1", 0x61),
    (&["num2", "numpad2"], "Num2", "num2", 0x62),
    (&["num3", "numpad3"], "Num3", "num3", 0x63),
    (&["num4", "numpad4"], "Num4", "num4", 0x64),
    (&["num5", "numpad5"], "Num5", "num5", 0x65),
    (&["num6", "numpad6"], "Num6", "num6", 0x66),
    (&["num7", "numpad7"], "Num7", "num7", 0x67),
    (&["num8", "numpad8"], "Num8", "num8", 0x68),
    (&["num9", "numpad9"], "Num9", "num9", 0x69),
    (&["nummul", "multiply"], "Num*", "nummul", 0x6A),
    (&["numadd", "add"], "Num+", "numadd", 0x6B),
    (&["numsub", "subtract"], "Num-", "numsub", 0x6D),
    (&["numdec", "decimal"], "Num.", "numdec", 0x6E),
    (&["numdiv", "divide"], "Num/", "numdiv", 0x6F),
];

impl Hotkey {
    /// Default hotkey: Shift + Z
    pub const DEFAULT: Self = Self {
        modifiers: MOD_SHIFT.0,
        vk: b'Z' as u32,
    };

    /// Constructs a validated hotkey from raw modifier flags and virtual key code (used by
    /// the live key-capture dialog).
    pub fn from_parts(mut modifiers: u32, vk: u32) -> Result<Self, String> {
        let valid_mods = MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0 | MOD_WIN.0;
        modifiers &= valid_mods;

        // Prevent locking out Escape (dialog cancel) or primary mouse buttons.
        if vk == 0x1B && modifiers == 0 {
            return Err("bare Escape cannot be bound as a hotkey (add a modifier)".to_string());
        }
        if matches!(vk, 0x01 | 0x02) {
            return Err("left and right mouse buttons cannot be bound as hotkeys".to_string());
        }

        // If the primary key itself is a side-specific modifier (e.g. RAlt), clear its own
        // redundant modifier bit so pressing RAlt alone matches cleanly.
        match vk {
            0xA0 | 0xA1 => modifiers &= !MOD_SHIFT.0,
            0xA2 | 0xA3 => modifiers &= !MOD_CONTROL.0,
            0xA4 | 0xA5 => modifiers &= !MOD_ALT.0,
            _ => {}
        }

        if !is_supported_vk(vk) {
            return Err(format!("unsupported virtual key 0x{vk:02X}"));
        }

        Ok(Self { modifiers, vk })
    }

    /// Modifiers including `MOD_NOREPEAT` so holding the key won't rapidly toggle.
    #[must_use]
    pub fn register_modifiers(self) -> HOT_KEY_MODIFIERS {
        HOT_KEY_MODIFIERS(self.modifiers | MOD_NOREPEAT.0)
    }

    #[must_use]
    pub const fn modifiers(self) -> u32 {
        self.modifiers
    }

    #[must_use]
    pub const fn vk(self) -> u32 {
        self.vk
    }

    #[must_use]
    pub const fn is_mouse(self) -> bool {
        matches!(self.vk, 0x04..=0x06)
    }

    /// Returns `true` when this hotkey can be registered via Win32 `RegisterHotKey` in Toggle
    /// mode (avoiding global low-level hooks for standard combos like `Shift+Z` and `F1–F24`).
    #[must_use]
    pub const fn can_use_register_hotkey(self) -> bool {
        !self.is_mouse()
            && !is_side_modifier_vk(self.vk)
            && (self.modifiers != 0 || is_register_hotkey_standalone_vk(self.vk))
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
        Self::from_parts(modifiers, vk)
    }

    /// Human-readable label for tooltips and menus (e.g. `Shift+Z`, `Mouse4`, `RAlt`).
    #[must_use]
    pub fn display(self) -> String {
        self.format_parts(false)
    }

    /// Canonical ASCII CLI/INI token that safely round-trips through `parse` with no quoting
    /// ambiguity (e.g. `shift+z`, `ctrl+alt+backslash`, `mouse4`).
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

/// Unified RAII binding for a global hotkey across both Toggle and Push-to-Talk modes.
///
/// - Uses Win32 `RegisterHotKey` for standard keyboard combos in Toggle mode (zero hooks).
/// - Uses a lightweight `WH_KEYBOARD_LL` or `WH_MOUSE_LL` pass-through hook for Push-to-Talk
///   (to detect key-up reliably) or for bare single keys / mouse buttons in Toggle mode.
pub enum HotkeyBinding {
    Registered { hwnd: HWND, id: i32 },
    LowLevelHook { hook: HHOOK },
}

#[derive(Clone, Copy)]
struct HookTarget {
    hwnd_raw: isize,
    msg_down: u32,
    msg_up: u32,
    hotkey: Hotkey,
    exact_modifiers: bool,
    is_down: bool,
}

thread_local! {
    static ACTIVE_HOOK: Cell<Option<HookTarget>> = const { Cell::new(None) };
}

impl HotkeyBinding {
    pub fn bind(
        hwnd: HWND,
        register_id: i32,
        msg_down: u32,
        msg_up: u32,
        hotkey: Hotkey,
        mode: HotkeyMode,
    ) -> windows::core::Result<Self> {
        if mode == HotkeyMode::Toggle && hotkey.can_use_register_hotkey() {
            unsafe {
                RegisterHotKey(
                    Some(hwnd),
                    register_id,
                    hotkey.register_modifiers(),
                    hotkey.vk(),
                )?;
            }
            return Ok(Self::Registered {
                hwnd,
                id: register_id,
            });
        }

        // Low-level hook path (used for PTT, bare keys in Toggle mode, and mouse buttons).
        // Exact modifier matching is enforced in Toggle mode so e.g. Ctrl+V does not trigger
        // a bare `V` toggle, whereas PTT allows extra modifiers (Shift/Ctrl for sprint/crouch).
        let target = HookTarget {
            hwnd_raw: hwnd.0 as isize,
            msg_down,
            msg_up,
            hotkey,
            exact_modifiers: mode == HotkeyMode::Toggle,
            is_down: false,
        };
        ACTIVE_HOOK.set(Some(target));

        let hook_res = unsafe {
            if hotkey.is_mouse() {
                SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_ll_proc), None, 0)
            } else {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_ll_proc), None, 0)
            }
        };

        match hook_res {
            Ok(hook) => Ok(Self::LowLevelHook { hook }),
            Err(err) => {
                ACTIVE_HOOK.set(None);
                Err(err)
            }
        }
    }
}

impl Drop for HotkeyBinding {
    fn drop(&mut self) {
        match *self {
            Self::Registered { hwnd, id } => unsafe {
                let _ = UnregisterHotKey(Some(hwnd), id);
            },
            Self::LowLevelHook { hook } => {
                ACTIVE_HOOK.set(None);
                unsafe {
                    let _ = UnhookWindowsHookEx(hook);
                }
            }
        }
    }
}

/// Evaluates whether `current_mods` satisfies `required_mods` under Toggle (`exact = true`)
/// or Push-to-Talk (`exact = false`) rules.
#[must_use]
pub const fn modifiers_match(required_mods: u32, current_mods: u32, exact: bool) -> bool {
    if exact {
        current_mods == required_mods
    } else {
        (current_mods & required_mods) == required_mods
    }
}

fn current_async_modifiers(ignore_vk: u32) -> u32 {
    let mut mods = 0u32;
    unsafe {
        if !matches!(ignore_vk, 0xA2 | 0xA3)
            && (GetAsyncKeyState(i32::from(VK_CONTROL.0)) as u16) & 0x8000 != 0
        {
            mods |= MOD_CONTROL.0;
        }
        if !matches!(ignore_vk, 0xA4 | 0xA5)
            && (GetAsyncKeyState(i32::from(VK_MENU.0)) as u16) & 0x8000 != 0
        {
            mods |= MOD_ALT.0;
        }
        if !matches!(ignore_vk, 0xA0 | 0xA1)
            && (GetAsyncKeyState(i32::from(VK_SHIFT.0)) as u16) & 0x8000 != 0
        {
            mods |= MOD_SHIFT.0;
        }
        if ((GetAsyncKeyState(i32::from(VK_LWIN.0)) as u16)
            | (GetAsyncKeyState(i32::from(VK_RWIN.0)) as u16))
            & 0x8000
            != 0
        {
            mods |= MOD_WIN.0;
        }
    }
    mods
}

fn handle_hook_event(vk: u32, pressed: bool) {
    let Some(mut target) = ACTIVE_HOOK.get() else {
        return;
    };
    if vk != target.hotkey.vk() {
        return;
    }

    if pressed {
        if target.is_down {
            return; // Ignore key-repeat while held.
        }
        let current = current_async_modifiers(vk);
        if !modifiers_match(target.hotkey.modifiers(), current, target.exact_modifiers) {
            return;
        }
        target.is_down = true;
        ACTIVE_HOOK.set(Some(target));
        let hwnd = HWND(target.hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(Some(hwnd), target.msg_down, WPARAM(0), LPARAM(0));
        }
    } else if target.is_down {
        target.is_down = false;
        ACTIVE_HOOK.set(Some(target));
        let hwnd = HWND(target.hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(Some(hwnd), target.msg_up, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn keyboard_ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
            handle_hook_event(kb.vkCode, true);
        } else if msg == WM_KEYUP || msg == WM_SYSKEYUP {
            handle_hook_event(kb.vkCode, false);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn mouse_ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        match msg {
            WM_MBUTTONDOWN => handle_hook_event(0x04, true),
            WM_MBUTTONUP => handle_hook_event(0x04, false),
            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                let xbutton = (ms.mouseData >> 16) & 0xFFFF;
                let vk = match xbutton {
                    1 => Some(0x05), // Mouse4 / XBUTTON1
                    2 => Some(0x06), // Mouse5 / XBUTTON2
                    _ => None,
                };
                if let Some(vk) = vk {
                    handle_hook_event(vk, msg == WM_XBUTTONDOWN);
                }
            }
            _ => {}
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

const fn is_register_hotkey_standalone_vk(vk: u32) -> bool {
    matches!(vk, 0x70..=0x87 | 0x13 | 0x91)
}

const fn is_side_modifier_vk(vk: u32) -> bool {
    matches!(vk, 0xA0..=0xA5)
}

fn is_supported_vk(vk: u32) -> bool {
    matches!(vk, 0x30..=0x39 | 0x41..=0x5A | 0x70..=0x87)
        || NAMED_KEYS.iter().any(|(_, _, _, code)| *code == vk)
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
        assert!(hk.can_use_register_hotkey());
        assert!(!hk.is_mouse());
    }

    #[test]
    fn parses_multi_modifiers_and_function_keys() {
        let hk = Hotkey::parse("Ctrl + Alt + F9").unwrap();
        assert_eq!(hk.modifiers, MOD_CONTROL.0 | MOD_ALT.0);
        assert_eq!(hk.vk, 0x78);
        assert_eq!(hk.display(), "Ctrl+Alt+F9");
        assert_eq!(hk.to_arg(), "ctrl+alt+f9");
        assert!(hk.can_use_register_hotkey());
    }

    #[test]
    fn allows_single_keys_side_modifiers_and_mouse_buttons() {
        let v = Hotkey::parse("v").unwrap();
        assert_eq!(v.display(), "V");
        assert_eq!(v.to_arg(), "v");
        assert!(!v.can_use_register_hotkey());

        let caps = Hotkey::parse("capslock").unwrap();
        assert_eq!(caps.display(), "CapsLock");
        assert!(!caps.can_use_register_hotkey());

        let ralt = Hotkey::parse("ralt").unwrap();
        assert_eq!(ralt.display(), "RAlt");
        assert_eq!(ralt.modifiers(), 0);
        assert!(!ralt.can_use_register_hotkey());

        let m4 = Hotkey::parse("mouse4").unwrap();
        assert_eq!(m4.display(), "Mouse4");
        assert!(m4.is_mouse());
        assert!(!m4.can_use_register_hotkey());

        let f12 = Hotkey::parse("F12").unwrap();
        assert_eq!(f12.display(), "F12");
        assert!(f12.can_use_register_hotkey());
    }

    #[test]
    fn roundtrips_all_named_keys_and_punctuation() {
        for &(aliases, label, arg, vk) in NAMED_KEYS {
            for &alias in aliases {
                let spec = format!("ctrl+shift+{alias}");
                let hk = Hotkey::parse(&spec).unwrap();
                assert_eq!(hk.vk(), vk);
                assert_eq!(Hotkey::parse(&hk.to_arg()).unwrap(), hk);
                if !is_side_modifier_vk(vk) {
                    assert_eq!(hk.display(), format!("Ctrl+Shift+{label}"));
                    assert_eq!(hk.to_arg(), format!("ctrl+shift+{arg}"));
                }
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
        assert!(Hotkey::parse("esc").is_err());
        assert!(Hotkey::from_parts(0, 0x01).is_err());
        assert!(Hotkey::from_parts(0, 0x02).is_err());
    }

    #[test]
    fn modifier_matching_distinguishes_toggle_exact_vs_ptt_subset() {
        // Toggle mode (exact = true): Ctrl+V must NOT trigger bare V.
        assert!(modifiers_match(0, 0, true));
        assert!(!modifiers_match(0, MOD_CONTROL.0, true));
        assert!(modifiers_match(MOD_SHIFT.0, MOD_SHIFT.0, true));
        assert!(!modifiers_match(
            MOD_SHIFT.0,
            MOD_SHIFT.0 | MOD_CONTROL.0,
            true
        ));

        // PTT mode (exact = false): holding Shift/Ctrl while pressing bare V still activates PTT.
        assert!(modifiers_match(0, 0, false));
        assert!(modifiers_match(0, MOD_SHIFT.0 | MOD_CONTROL.0, false));
        assert!(modifiers_match(
            MOD_SHIFT.0,
            MOD_SHIFT.0 | MOD_CONTROL.0,
            false
        ));
        assert!(!modifiers_match(MOD_SHIFT.0, MOD_CONTROL.0, false));
    }
}
