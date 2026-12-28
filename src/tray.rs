use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, HMENU, MB_ICONERROR, MB_OK, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage,
    WINDOW_EX_STYLE, WM_APP, WM_COMMAND, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{PCWSTR, w};

use crate::audio::{MicController, MicScope, MicState, MicStatus};
use crate::autostart;
use crate::hotkey::Hotkey;
use crate::icon::{IconKind, TrayIcons};
use crate::sound::{Cue, SoundPlayer};

const HOTKEY_ID: i32 = 1;
const TRAY_ICON_ID: u32 = 1;

const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_AUDIO_VOLUME_CHANGED: u32 = WM_APP + 2;
const WM_AUDIO_DEVICES_CHANGED: u32 = WM_APP + 3;

const CMD_TOGGLE: usize = 1001;
const CMD_PAUSE_HOTKEY: usize = 1002;
const CMD_SOUND: usize = 1003;
const CMD_ALL_MICS: usize = 1004;
const CMD_AUTOSTART: usize = 1005;
const CMD_EXIT: usize = 1006;

pub struct AppConfig {
    pub hotkey: Hotkey,
    pub sound_enabled: bool,
    pub scope: MicScope,
    pub startup_args: Vec<String>,
}

struct AppState {
    hwnd: HWND,
    hotkey: Hotkey,
    hotkey_active: bool,
    sound_enabled: bool,
    startup_args: Vec<String>,
    mic: MicController,
    icons: TrayIcons,
    sound: SoundPlayer,
}

enum CommandEffect {
    None,
    ShowError(String),
    Destroy(HWND),
}

static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

pub fn run(config: AppConfig) -> windows::core::Result<()> {
    unsafe {
        let hmodule = GetModuleHandleW(None)?;
        let hinstance: HINSTANCE = hmodule.into();
        let class_name = w!("MicToggleShiftZWindowClass");

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            w!("Mic Toggle"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )?;

        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        TASKBAR_CREATED_MSG.store(taskbar_created_msg, Ordering::Relaxed);

        if RegisterHotKey(
            Some(hwnd),
            HOTKEY_ID,
            config.hotkey.register_modifiers(),
            config.hotkey.vk,
        )
        .is_err()
        {
            let msg = format!(
                "Could not register global hotkey {}.\n\nAnother application may already be using it. You can pass --hotkey <keys> (e.g. --hotkey ctrl+shift+z) to choose a different shortcut.",
                config.hotkey.display()
            );
            show_error_dialog("Mic Toggle — Hotkey In Use", &msg);
            let _ = DestroyWindow(hwnd);
            return Err(windows::core::Error::from_thread());
        }

        let icons = TrayIcons::create()?;
        let sound = SoundPlayer::new();
        let mic = MicController::new(
            config.scope,
            Some((hwnd, WM_AUDIO_VOLUME_CHANGED, WM_AUDIO_DEVICES_CHANGED)),
        )?;

        let mut state = AppState {
            hwnd,
            hotkey: config.hotkey,
            hotkey_active: true,
            sound_enabled: config.sound_enabled,
            startup_args: config.startup_args,
            mic,
            icons,
            sound,
        };

        state.add_tray_icon();

        APP.with(|cell| {
            *cell.borrow_mut() = Some(state);
        });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Cleanup on clean exit
        APP.with(|cell| {
            if let Some(state) = cell.borrow_mut().take() {
                if state.hotkey_active {
                    let _ = UnregisterHotKey(Some(state.hwnd), HOTKEY_ID);
                }
                state.remove_tray_icon();
            }
        });

        Ok(())
    }
}

impl AppState {
    fn build_nid(&mut self) -> (NOTIFYICONDATAW, MicStatus) {
        let status = self.mic.status();
        let icon_kind = match status.state {
            MicState::Live => IconKind::Live,
            MicState::Muted => IconKind::Muted,
            MicState::NoDevice => IconKind::Unavailable,
        };

        let state_label = match status.state {
            MicState::Live => "Mic: ON",
            MicState::Muted => "Mic: MUTED",
            MicState::NoDevice => "Mic: Not Found",
        };

        let hotkey_label = if self.hotkey_active {
            self.hotkey.display()
        } else {
            format!("{} paused", self.hotkey.display())
        };

        let tooltip = match (&status.device_name, status.device_count) {
            (Some(name), n) if n > 1 => format!("{state_label} ({hotkey_label})\n{name} (+{})", n - 1),
            (Some(name), _) => format!("{state_label} ({hotkey_label})\n{name}"),
            (None, _) => format!("{state_label} ({hotkey_label})"),
        };

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: self.icons.for_kind(icon_kind),
            ..Default::default()
        };

        write_wide_trunc(&tooltip, &mut nid.szTip);
        (nid, status)
    }

    fn add_tray_icon(&mut self) {
        let (nid, _) = self.build_nid();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    fn update_tray_icon(&mut self) {
        let (nid, _) = self.build_nid();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn remove_tray_icon(&self) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }

    fn toggle_mic(&mut self) {
        let status = self.mic.toggle();
        self.update_tray_icon();
        if self.sound_enabled {
            match status.state {
                MicState::Live => self.sound.play(Cue::Unmuted),
                MicState::Muted => self.sound.play(Cue::Muted),
                MicState::NoDevice => {}
            }
        }
    }

    fn toggle_hotkey_pause(&mut self) -> Option<String> {
        let mut error = None;
        unsafe {
            if self.hotkey_active {
                let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
                self.hotkey_active = false;
            } else if RegisterHotKey(
                Some(self.hwnd),
                HOTKEY_ID,
                self.hotkey.register_modifiers(),
                self.hotkey.vk,
            )
            .is_ok()
            {
                self.hotkey_active = true;
            } else {
                error = Some(format!(
                    "Could not re-register {}. Another app may be using it.",
                    self.hotkey.display()
                ));
            }
        }
        self.update_tray_icon();
        error
    }

    fn build_context_menu(&mut self) -> Option<(HWND, HMENU)> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;

            let status = self.mic.status();
            let header = match (&status.device_name, status.state) {
                (Some(name), MicState::Live) => format!("Mic: ON — {name}"),
                (Some(name), MicState::Muted) => format!("Mic: MUTED — {name}"),
                (_, MicState::NoDevice) => "No active microphone found".to_string(),
                (None, MicState::Live) => "Mic: ON".to_string(),
                (None, MicState::Muted) => "Mic: MUTED".to_string(),
            };
            append_menu_item(menu, MF_STRING | MF_GRAYED, 0, &header);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            let toggle_text = format!("Toggle Mic ({})", self.hotkey.display());
            append_menu_item(menu, MF_STRING, CMD_TOGGLE, &toggle_text);

            let pause_flags = if !self.hotkey_active {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            append_menu_item(menu, pause_flags, CMD_PAUSE_HOTKEY, "Pause Hotkey");

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            let sound_flags = if self.sound_enabled {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            append_menu_item(menu, sound_flags, CMD_SOUND, "Sound Feedback");

            let all_mics_flags = if self.mic.scope() == MicScope::AllActiveDevices {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            append_menu_item(menu, all_mics_flags, CMD_ALL_MICS, "Mute All Microphones");

            let autostart_flags = if autostart::is_enabled() {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            append_menu_item(menu, autostart_flags, CMD_AUTOSTART, "Start with Windows");

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_menu_item(menu, MF_STRING, CMD_EXIT, "Quit");

            Some((self.hwnd, menu))
        }
    }

    fn handle_command(&mut self, cmd: usize) -> CommandEffect {
        match cmd {
            CMD_TOGGLE => {
                self.toggle_mic();
                CommandEffect::None
            }
            CMD_PAUSE_HOTKEY => match self.toggle_hotkey_pause() {
                Some(msg) => CommandEffect::ShowError(msg),
                None => CommandEffect::None,
            },
            CMD_SOUND => {
                self.sound_enabled = !self.sound_enabled;
                CommandEffect::None
            }
            CMD_ALL_MICS => {
                let next = match self.mic.scope() {
                    MicScope::DefaultDevices => MicScope::AllActiveDevices,
                    MicScope::AllActiveDevices => MicScope::DefaultDevices,
                };
                self.mic.set_scope(next);
                self.update_tray_icon();
                CommandEffect::None
            }
            CMD_AUTOSTART => {
                let enable = !autostart::is_enabled();
                let _ = autostart::set_enabled(enable, &self.startup_args);
                CommandEffect::None
            }
            CMD_EXIT => CommandEffect::Destroy(self.hwnd),
            _ => CommandEffect::None,
        }
    }
}

fn dispatch_command(cmd: usize) {
    let effect = APP.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .map_or(CommandEffect::None, |state| state.handle_command(cmd))
    });

    match effect {
        CommandEffect::None => {}
        CommandEffect::ShowError(msg) => show_error_dialog("Mic Toggle", &msg),
        CommandEffect::Destroy(hwnd) => unsafe {
            let _ = DestroyWindow(hwnd);
        },
    }
}

fn show_context_menu() {
    // Build the menu while borrowing APP, then release the borrow BEFORE entering
    // TrackPopupMenu's nested modal message loop to prevent RefCell re-entrancy.
    let menu_info = APP.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .and_then(|state| state.build_context_menu())
    });

    let Some((hwnd, menu)) = menu_info else {
        return;
    };

    let selected = unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as usize
    };

    if selected != 0 {
        dispatch_command(selected);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            if wparam.0 as i32 == HOTKEY_ID {
                APP.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.toggle_mic();
                    }
                });
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_LBUTTONUP => {
                    APP.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            state.toggle_mic();
                        }
                    });
                }
                WM_RBUTTONUP => {
                    show_context_menu();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_AUDIO_VOLUME_CHANGED => {
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.update_tray_icon();
                }
            });
            LRESULT(0)
        }
        WM_AUDIO_DEVICES_CHANGED => {
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.mic.refresh_endpoints();
                    state.update_tray_icon();
                }
            });
            LRESULT(0)
        }
        WM_COMMAND => {
            dispatch_command(wparam.0 & 0xFFFF);
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            let taskbar_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
            if taskbar_msg != 0 && msg == taskbar_msg {
                APP.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.add_tray_icon();
                    }
                });
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }
}

fn append_menu_item(
    menu: HMENU,
    flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
    id: usize,
    text: &str,
) {
    let wide = to_wide_null(text);
    unsafe {
        let _ = AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr()));
    }
}

fn write_wide_trunc(text: &str, buf: &mut [u16]) {
    if buf.is_empty() {
        return;
    }
    let max_chars = buf.len() - 1;
    let mut i = 0;
    for unit in OsStr::new(text).encode_wide() {
        if i >= max_chars {
            break;
        }
        buf[i] = unit;
        i += 1;
    }
    buf[i] = 0;
}

fn to_wide_null(text: &str) -> Vec<u16> {
    OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn show_error_dialog(title: &str, body: &str) {
    let title_w = to_wide_null(title);
    let body_w = to_wide_null(body);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}
