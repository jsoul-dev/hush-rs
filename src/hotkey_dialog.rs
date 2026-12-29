use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, COLOR_BTNFACE, CreateFontW, DeleteObject, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FW_NORMAL, FW_SEMIBOLD, GetMonitorInfoW, HBRUSH, HFONT,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CallNextHookEx, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GetForegroundWindow, GetMessageW, HHOOK, HMENU,
    KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, PostMessageW, PostQuitMessage, RegisterClassW,
    SC_KEYMENU, SW_SHOW, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowPos,
    SetWindowTextW, SetWindowsHookExW, ShowWindow, TranslateMessage, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_KEYDOWN, WM_KEYUP, WM_SETFONT, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_EX_TOPMOST, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::hotkey::{Hotkey, ModifierTracker, decode_mouse_button};

const DIALOG_CLASS: PCWSTR = w!("HushRsHotkeyDialogClass");
const WM_CAPTURED_HOTKEY: u32 = WM_APP + 50;
const WM_CAPTURE_CANCEL: u32 = WM_APP + 51;

// Standard Win32 STATIC control styles
const SS_LEFT: u32 = 0x0000;
const SS_CENTER: u32 = 0x0001;
const SS_CENTERIMAGE: u32 = 0x0200;
const SS_SUNKEN: u32 = 0x1000;

const ID_PREVIEW: usize = 2001;
const ID_BTN_SAVE: usize = 2002;
const ID_BTN_RESET: usize = 2003;
const ID_BTN_CANCEL: usize = 2004;

struct DialogState {
    preview_hwnd: HWND,
    captured: Hotkey,
    result: Option<Hotkey>,
    done: bool,
}

/// Pure capture reducer built on `hotkey::ModifierTracker` so modifier combos (`Shift+Z`,
/// `Ctrl+X`, `Alt+X`, `Win+S`, `Shift+Mouse4`) and standalone side modifiers (`LShift`, `RAlt`)
/// all capture deterministically.
#[derive(Debug, Clone, Copy, Default)]
struct CaptureSession {
    mods: ModifierTracker,
}

impl CaptureSession {
    fn on_key_event(&mut self, vk: u32, pressed: bool) -> Option<Hotkey> {
        if ModifierTracker::is_modifier_vk(vk) {
            if pressed {
                let had_other_mods = self.mods.has_other_modifiers(vk);
                self.mods.update_modifier(vk, true);
                if !had_other_mods {
                    return Hotkey::from_parts(0, vk).ok();
                }
            } else {
                self.mods.update_modifier(vk, false);
            }
            return None;
        }

        if !pressed {
            return None;
        }

        Hotkey::from_parts(self.mods.active_modifiers(vk), vk).ok()
    }

    fn on_mouse_button(self, vk: u32) -> Option<Hotkey> {
        Hotkey::from_parts(self.mods.active_modifiers(vk), vk).ok()
    }

    const fn active_modifiers(self) -> u32 {
        self.mods.active_modifiers(0)
    }
}

thread_local! {
    static DIALOG_STATE: RefCell<Option<DialogState>> = const { RefCell::new(None) };
    static CAPTURE_HWND: Cell<isize> = const { Cell::new(0) };
    static CAPTURE_SESSION: Cell<CaptureSession> = const { Cell::new(CaptureSession { mods: ModifierTracker::new() }) };
}

struct CaptureHooks {
    kb: Option<HHOOK>,
    mouse: Option<HHOOK>,
}

impl Drop for CaptureHooks {
    fn drop(&mut self) {
        CAPTURE_HWND.set(0);
        CAPTURE_SESSION.set(CaptureSession::default());
        unsafe {
            if let Some(h) = self.kb.take() {
                let _ = UnhookWindowsHookEx(h);
            }
            if let Some(h) = self.mouse.take() {
                let _ = UnhookWindowsHookEx(h);
            }
        }
    }
}

/// Opens a centered native Win32 dialog that captures a single key, modifier combo, or
/// Mouse3/Mouse4/Mouse5 button live. Returns `Some(new_hotkey)` on Save, or `None` on Cancel.
pub fn show_hotkey_dialog(current: Hotkey) -> Option<Hotkey> {
    unsafe {
        let hmodule = GetModuleHandleW(None).ok()?;
        let hinstance: HINSTANCE = hmodule.into();

        let wc = WNDCLASSW {
            lpfnWndProc: Some(dialog_wnd_proc),
            hInstance: hinstance,
            lpszClassName: DIALOG_CLASS,
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as *mut core::ffi::c_void),
            ..Default::default()
        };
        let _ = RegisterClassW(&raw const wc);

        let mut mon = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let work = if GetMonitorInfoW(hmon, &raw mut mon).as_bool() {
            mon.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720,
            }
        };

        let base_w = 360;
        let base_h = 205;
        let cx = work.left + (work.right - work.left - base_w) / 2;
        let cy = work.top + (work.bottom - work.top - base_h) / 2;

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_DLGMODALFRAME,
            DIALOG_CLASS,
            w!("hush-rs — Change Hotkey"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            cx,
            cy,
            base_w,
            base_h,
            None,
            None,
            Some(hinstance),
            None,
        )
        .ok()?;

        let dpi = GetDpiForWindow(hwnd).max(96);
        let sc = |v: i32| ((v as f32) * (dpi as f32 / 96.0)).round() as i32;

        let win_w = sc(base_w);
        let win_h = sc(base_h);
        let win_x = work.left + (work.right - work.left - win_w) / 2;
        let win_y = work.top + (work.bottom - work.top - win_h) / 2;
        let _ = SetWindowPos(hwnd, None, win_x, win_y, win_w, win_h, SWP_NOZORDER);

        let body_font = create_ui_font(sc(14), FW_NORMAL.0 as i32);
        let preview_font = create_ui_font(sc(20), FW_SEMIBOLD.0 as i32);

        let prompt = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("Press any key, modifier combo, or Mouse4/Mouse5:"),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(SS_LEFT),
            sc(18),
            sc(14),
            sc(310),
            sc(22),
            Some(hwnd),
            None,
            Some(hinstance),
            None,
        );

        let initial_text = to_wide_null(&current.display());
        let preview = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            PCWSTR(initial_text.as_ptr()),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WINDOW_STYLE(SS_CENTER | SS_CENTERIMAGE | SS_SUNKEN),
            sc(18),
            sc(42),
            sc(310),
            sc(46),
            Some(hwnd),
            Some(HMENU(ID_PREVIEW as *mut core::ffi::c_void)),
            Some(hinstance),
            None,
        );

        let hint = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("Applies to both Toggle and Push-to-Talk. Esc cancels."),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(SS_LEFT),
            sc(18),
            sc(96),
            sc(310),
            sc(20),
            Some(hwnd),
            None,
            Some(hinstance),
            None,
        );

        let btn_reset = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            w!("Reset (Shift+Z)"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            sc(18),
            sc(126),
            sc(118),
            sc(30),
            Some(hwnd),
            Some(HMENU(ID_BTN_RESET as *mut core::ffi::c_void)),
            Some(hinstance),
            None,
        );

        let btn_save = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            w!("Save"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            sc(168),
            sc(126),
            sc(76),
            sc(30),
            Some(hwnd),
            Some(HMENU(ID_BTN_SAVE as *mut core::ffi::c_void)),
            Some(hinstance),
            None,
        );

        let btn_cancel = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            w!("Cancel"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            sc(252),
            sc(126),
            sc(76),
            sc(30),
            Some(hwnd),
            Some(HMENU(ID_BTN_CANCEL as *mut core::ffi::c_void)),
            Some(hinstance),
            None,
        );

        for ctrl in [prompt, hint, btn_reset, btn_save, btn_cancel]
            .into_iter()
            .flatten()
        {
            apply_font(ctrl, body_font);
        }

        let preview_hwnd = if let Ok(h) = preview {
            apply_font(h, preview_font);
            h
        } else {
            let _ = DestroyWindow(hwnd);
            delete_font(body_font);
            delete_font(preview_font);
            return None;
        };

        DIALOG_STATE.with(|cell| {
            *cell.borrow_mut() = Some(DialogState {
                preview_hwnd,
                captured: current,
                result: None,
                done: false,
            });
        });

        CAPTURE_SESSION.set(CaptureSession::default());
        CAPTURE_HWND.set(hwnd.0 as isize);
        let hooks = CaptureHooks {
            kb: SetWindowsHookExW(WH_KEYBOARD_LL, Some(capture_kb_proc), None, 0).ok(),
            mouse: SetWindowsHookExW(WH_MOUSE_LL, Some(capture_mouse_proc), None, 0).ok(),
        };

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while !is_dialog_done() {
            let ret = GetMessageW(&raw mut msg, None, 0, 0).0;
            if ret == 0 {
                // Re-post WM_QUIT so the outer tray message loop exits cleanly instead of hanging.
                PostQuitMessage(msg.wParam.0 as i32);
                break;
            }
            if ret < 0 {
                break;
            }
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }

        drop(hooks);

        let final_result =
            DIALOG_STATE.with(|cell| cell.borrow_mut().take().and_then(|s| s.result));
        let _ = DestroyWindow(hwnd);
        delete_font(body_font);
        delete_font(preview_font);

        final_result
    }
}

fn is_dialog_done() -> bool {
    DIALOG_STATE.with(|cell| cell.borrow().as_ref().is_none_or(|s| s.done))
}

unsafe fn create_ui_font(height: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

unsafe fn apply_font(hwnd: HWND, font: HFONT) {
    if !font.is_invalid() {
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }
    }
}

unsafe fn delete_font(font: HFONT) {
    if !font.is_invalid() {
        unsafe {
            let _ = DeleteObject(font.into());
        }
    }
}

fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn dialog_is_foreground(target_raw: isize) -> bool {
    if target_raw == 0 {
        return false;
    }
    let fg = unsafe { GetForegroundWindow() };
    fg.0 as isize == target_raw
}

unsafe extern "system" fn capture_kb_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let target_raw = CAPTURE_HWND.get();
    if code >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = kb.vkCode;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        if is_up && ModifierTracker::is_modifier_vk(vk) {
            let mut session = CAPTURE_SESSION.get();
            let _ = session.on_key_event(vk, false);
            CAPTURE_SESSION.set(session);
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }

        if dialog_is_foreground(target_raw) && is_down {
            let mut session = CAPTURE_SESSION.get();
            let hwnd = HWND(target_raw as *mut core::ffi::c_void);

            if vk == u32::from(VK_ESCAPE.0) && session.active_modifiers() == 0 {
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_CAPTURE_CANCEL, WPARAM(0), LPARAM(0));
                }
                return LRESULT(1);
            }

            if let Some(hk) = session.on_key_event(vk, true) {
                unsafe {
                    let _ = PostMessageW(
                        Some(hwnd),
                        WM_CAPTURED_HOTKEY,
                        WPARAM(hk.modifiers() as usize),
                        LPARAM(hk.vk() as isize),
                    );
                }
            }
            CAPTURE_SESSION.set(session);

            // Consume non-modifier keys and Win keys while foreground so OS shortcuts and the
            // Windows Start Menu don't trigger during capture; key-ups always flow through.
            if !ModifierTracker::is_modifier_vk(vk) || matches!(vk, 0x5B | 0x5C) {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn capture_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let target_raw = CAPTURE_HWND.get();
    if code >= 0 && lparam.0 != 0 && dialog_is_foreground(target_raw) {
        let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if let Some((vk, true)) = decode_mouse_button(wparam.0 as u32, ms.mouseData) {
            let session = CAPTURE_SESSION.get();
            if let Some(hk) = session.on_mouse_button(vk) {
                let hwnd = HWND(target_raw as *mut core::ffi::c_void);
                unsafe {
                    let _ = PostMessageW(
                        Some(hwnd),
                        WM_CAPTURED_HOTKEY,
                        WPARAM(hk.modifiers() as usize),
                        LPARAM(hk.vk() as isize),
                    );
                }
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CAPTURED_HOTKEY => {
            let mods = wparam.0 as u32;
            let vk = lparam.0 as u32;
            if let Ok(hk) = Hotkey::from_parts(mods, vk) {
                DIALOG_STATE.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut()
                        && let Some(st) = guard.as_mut()
                    {
                        st.captured = hk;
                        let wide = to_wide_null(&hk.display());
                        unsafe {
                            let _ = SetWindowTextW(st.preview_hwnd, PCWSTR(wide.as_ptr()));
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_CAPTURE_CANCEL | WM_CLOSE | WM_DESTROY => {
            DIALOG_STATE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    st.result = None;
                    st.done = true;
                }
            });
            LRESULT(0)
        }
        WM_COMMAND => {
            let notify = (wparam.0 >> 16) & 0xFFFF;
            if notify != 0 {
                return LRESULT(0);
            }
            let id = wparam.0 & 0xFFFF;
            DIALOG_STATE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut()
                    && let Some(st) = guard.as_mut()
                {
                    match id {
                        ID_BTN_SAVE => {
                            st.result = Some(st.captured);
                            st.done = true;
                        }
                        ID_BTN_RESET => {
                            st.captured = Hotkey::DEFAULT;
                            let wide = to_wide_null(&st.captured.display());
                            unsafe {
                                let _ = SetWindowTextW(st.preview_hwnd, PCWSTR(wide.as_ptr()));
                            }
                        }
                        ID_BTN_CANCEL => {
                            st.result = None;
                            st.done = true;
                        }
                        _ => {}
                    }
                }
            });
            LRESULT(0)
        }
        WM_SYSCOMMAND => {
            if (wparam.0 & 0xFFF0) == SC_KEYMENU as usize {
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_modifier_combos_standalone_modifiers_and_mouse_combos() {
        let mut session = CaptureSession::default();

        assert_eq!(
            session.on_key_event(0xA0, true).unwrap().display(),
            "LShift"
        );
        assert_eq!(
            session
                .on_key_event(u32::from(b'Z'), true)
                .unwrap()
                .display(),
            "Shift+Z"
        );
        assert!(session.on_key_event(u32::from(b'Z'), false).is_none());
        assert!(session.on_key_event(0xA0, false).is_none());

        assert_eq!(session.on_key_event(0xA2, true).unwrap().display(), "LCtrl");
        assert_eq!(
            session
                .on_key_event(u32::from(b'X'), true)
                .unwrap()
                .display(),
            "Ctrl+X"
        );
        assert!(session.on_key_event(0xA2, false).is_none());

        assert_eq!(session.on_key_event(0xA4, true).unwrap().display(), "LAlt");
        assert_eq!(
            session
                .on_key_event(u32::from(b'X'), true)
                .unwrap()
                .display(),
            "Alt+X"
        );
        assert!(session.on_key_event(0xA4, false).is_none());

        assert!(session.on_key_event(0xA2, true).is_some());
        assert!(session.on_key_event(0xA0, true).is_none());
        assert_eq!(
            session
                .on_key_event(u32::from(b'M'), true)
                .unwrap()
                .display(),
            "Ctrl+Shift+M"
        );
        assert!(session.on_key_event(0xA0, false).is_none());
        assert!(session.on_key_event(0xA2, false).is_none());

        assert!(session.on_key_event(0xA0, true).is_some());
        assert_eq!(
            session.on_mouse_button(0x05).unwrap().display(),
            "Shift+Mouse4"
        );
        assert!(session.on_key_event(0xA0, false).is_none());

        assert_eq!(
            session
                .on_key_event(u32::from(b'V'), true)
                .unwrap()
                .display(),
            "V"
        );
    }
}
