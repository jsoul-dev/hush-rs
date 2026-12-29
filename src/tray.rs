use std::cell::{Cell, RefCell};
use std::sync::Arc;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, HMENU, MB_ICONERROR, MB_OK, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

use crate::audio::{AudioEvent, MicController, MicScope, MicState, MicStatus};
use crate::config::{self, AppConfig, ConfigPatch, ConfigSource};
use crate::hotkey::{Hotkey, RegisteredHotkey};
use crate::icon::TrayIcons;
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

// ============================================================================
// Pure Tray Controller (zero Win32 / COM calls; fully testable in-process)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuCommand {
    Toggle,
    PauseHotkey,
    ToggleSound,
    ToggleAllMics,
    ToggleAutostart,
    Exit,
}

impl MenuCommand {
    fn from_id(id: usize) -> Option<Self> {
        match id {
            CMD_TOGGLE => Some(Self::Toggle),
            CMD_PAUSE_HOTKEY => Some(Self::PauseHotkey),
            CMD_SOUND => Some(Self::ToggleSound),
            CMD_ALL_MICS => Some(Self::ToggleAllMics),
            CMD_AUTOSTART => Some(Self::ToggleAutostart),
            CMD_EXIT => Some(Self::Exit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrayView {
    state: MicState,
    tooltip: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MenuModel {
    header: String,
    toggle_label: String,
    hotkey_paused: bool,
    sound_enabled: bool,
    all_mics: bool,
    autostart_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TrayEffect {
    ToggleMic,
    AddTrayIcon(TrayView),
    UpdateTrayIcon(TrayView),
    PlayCue(Cue),
    UnregisterHotkey,
    RegisterHotkey(Hotkey),
    SetAudioScope(MicScope),
    PatchConfig(ConfigPatch),
    SetAutostart(bool),
    ShowError(String),
    Quit,
}

struct TrayController {
    config: AppConfig,
    hotkey_active: bool,
    autostart_enabled: bool,
    status: MicStatus,
}

impl TrayController {
    fn new(config: AppConfig, autostart_enabled: bool, initial_status: MicStatus) -> Self {
        Self {
            config,
            hotkey_active: true,
            autostart_enabled,
            status: initial_status,
        }
    }

    fn view(&self) -> TrayView {
        let state_label = match self.status.state {
            MicState::Live => "Mic: ON",
            MicState::Muted => "Mic: MUTED",
            MicState::NoDevice => "Mic: Not Found",
        };
        let hotkey_label = if self.hotkey_active {
            self.config.hotkey.display()
        } else {
            format!("{} paused", self.config.hotkey.display())
        };
        let tooltip = match (&self.status.device_name, self.status.device_count) {
            (Some(name), n) if n > 1 => {
                format!("{state_label} ({hotkey_label})\n{name} (+{})", n - 1)
            }
            (Some(name), _) => format!("{state_label} ({hotkey_label})\n{name}"),
            (None, _) => format!("{state_label} ({hotkey_label})"),
        };

        TrayView {
            state: self.status.state,
            tooltip,
        }
    }

    fn menu_model(&self) -> MenuModel {
        let header = match (&self.status.device_name, self.status.state) {
            (Some(name), MicState::Live) => format!("Mic: ON — {name}"),
            (Some(name), MicState::Muted) => format!("Mic: MUTED — {name}"),
            (_, MicState::NoDevice) => "No active microphone found".to_string(),
            (None, MicState::Live) => "Mic: ON".to_string(),
            (None, MicState::Muted) => "Mic: MUTED".to_string(),
        };

        MenuModel {
            header,
            toggle_label: format!("Toggle Mic ({})", self.config.hotkey.display()),
            hotkey_paused: !self.hotkey_active,
            sound_enabled: self.config.sound_enabled,
            all_mics: self.config.scope == MicScope::AllActiveDevices,
            autostart_enabled: self.autostart_enabled,
        }
    }

    fn on_toggle_completed(&mut self, new_status: MicStatus) -> Vec<TrayEffect> {
        self.status = new_status;
        let mut effects = vec![TrayEffect::UpdateTrayIcon(self.view())];
        if self.config.sound_enabled {
            match self.status.state {
                MicState::Live => effects.push(TrayEffect::PlayCue(Cue::Unmuted)),
                MicState::Muted => effects.push(TrayEffect::PlayCue(Cue::Muted)),
                MicState::NoDevice => {}
            }
        }
        effects
    }

    fn on_status_observed(&mut self, status: MicStatus) -> Vec<TrayEffect> {
        self.status = status;
        vec![TrayEffect::UpdateTrayIcon(self.view())]
    }

    fn on_taskbar_recreated(&self) -> Vec<TrayEffect> {
        vec![TrayEffect::AddTrayIcon(self.view())]
    }

    fn on_menu_command(&mut self, cmd: MenuCommand) -> Vec<TrayEffect> {
        match cmd {
            MenuCommand::Toggle => vec![TrayEffect::ToggleMic],
            MenuCommand::PauseHotkey => {
                if self.hotkey_active {
                    self.hotkey_active = false;
                    vec![
                        TrayEffect::UnregisterHotkey,
                        TrayEffect::UpdateTrayIcon(self.view()),
                    ]
                } else {
                    vec![TrayEffect::RegisterHotkey(self.config.hotkey)]
                }
            }
            MenuCommand::ToggleSound => {
                self.config.sound_enabled = !self.config.sound_enabled;
                vec![TrayEffect::PatchConfig(ConfigPatch::SoundEnabled(
                    self.config.sound_enabled,
                ))]
            }
            MenuCommand::ToggleAllMics => {
                self.config.scope = match self.config.scope {
                    MicScope::DefaultDevices => MicScope::AllActiveDevices,
                    MicScope::AllActiveDevices => MicScope::DefaultDevices,
                };
                vec![
                    TrayEffect::SetAudioScope(self.config.scope),
                    TrayEffect::PatchConfig(ConfigPatch::Scope(self.config.scope)),
                ]
            }
            MenuCommand::ToggleAutostart => vec![TrayEffect::SetAutostart(!self.autostart_enabled)],
            MenuCommand::Exit => vec![TrayEffect::Quit],
        }
    }

    fn on_hotkey_register_result(&mut self, ok: bool) -> Vec<TrayEffect> {
        if ok {
            self.hotkey_active = true;
            vec![TrayEffect::UpdateTrayIcon(self.view())]
        } else {
            self.hotkey_active = false;
            vec![
                TrayEffect::UpdateTrayIcon(self.view()),
                TrayEffect::ShowError(format!(
                    "Could not re-register {}. Another app may be using it.",
                    self.config.hotkey.display()
                )),
            ]
        }
    }

    fn on_autostart_result(
        &mut self,
        requested_enable: bool,
        res: Result<(), String>,
    ) -> Vec<TrayEffect> {
        match res {
            Ok(()) => {
                self.autostart_enabled = requested_enable;
                Vec::new()
            }
            Err(err) => vec![TrayEffect::ShowError(format!(
                "Could not update Start with Windows setting:\n\n{err}"
            ))],
        }
    }
}

// ============================================================================
// Thin Win32 Tray Shell Adapter
// ============================================================================

struct OwnedWindow(HWND);

impl OwnedWindow {
    fn hwnd(&self) -> HWND {
        self.0
    }

    fn release(mut self) -> HWND {
        let hwnd = self.0;
        self.0 = HWND::default();
        hwnd
    }
}

impl Drop for OwnedWindow {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

struct Win32Resources {
    hwnd: HWND,
    config_source: ConfigSource,
    hotkey_guard: Option<RegisteredHotkey>,
    mic: MicController,
    icons: TrayIcons,
    sound: SoundPlayer,
}

thread_local! {
    static TASKBAR_CREATED_MSG: Cell<u32> = const { Cell::new(0) };
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
    static CONTROLLER: RefCell<Option<TrayController>> = const { RefCell::new(None) };
    static RESOURCES: RefCell<Option<Win32Resources>> = const { RefCell::new(None) };
}

pub fn run(config: AppConfig, config_source: ConfigSource) -> windows::core::Result<()> {
    config::ensure_config_exists(config_source.path());

    unsafe {
        let hmodule = GetModuleHandleW(None)?;
        let hinstance: HINSTANCE = hmodule.into();
        let class_name = w!("HushRsWindowClass");

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            ..Default::default()
        };
        if RegisterClassW(&raw const wc) == 0 {
            let err = windows::core::Error::from_thread();
            show_error_dialog(
                "hush-rs",
                &format!("Failed to register window class: {err}"),
            );
            return Err(err);
        }

        let owned_window = OwnedWindow(CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            w!("hush-rs"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )?);
        let hwnd = owned_window.hwnd();

        TASKBAR_CREATED_MSG.set(RegisterWindowMessageW(w!("TaskbarCreated")));

        let hotkey_guard = match RegisteredHotkey::register(hwnd, HOTKEY_ID, config.hotkey) {
            Ok(guard) => guard,
            Err(err) => {
                let msg = format!(
                    "Could not register global hotkey {}.\n\nAnother application may already be using it. You can pass --hotkey <keys> (e.g. --hotkey ctrl+shift+z) to choose a different shortcut.",
                    config.hotkey.display()
                );
                show_error_dialog("hush-rs — Hotkey In Use", &msg);
                return Err(err);
            }
        };

        let icons = match TrayIcons::create() {
            Ok(i) => i,
            Err(err) => {
                show_error_dialog("hush-rs", &format!("Failed to create tray icons: {err}"));
                return Err(err);
            }
        };

        let hwnd_raw = hwnd.0 as isize;
        let audio_cb = Arc::new(move |event: AudioEvent| {
            let msg = match event {
                AudioEvent::VolumeChanged => WM_AUDIO_VOLUME_CHANGED,
                AudioEvent::DevicesChanged => WM_AUDIO_DEVICES_CHANGED,
            };
            let target = HWND(hwnd_raw as *mut core::ffi::c_void);
            let _ = PostMessageW(Some(target), msg, WPARAM(0), LPARAM(0));
        });

        let mut mic = match MicController::new(config.scope, Some(audio_cb)) {
            Ok(m) => m,
            Err(err) => {
                show_error_dialog(
                    "hush-rs",
                    &format!("Failed to initialize Windows Core Audio: {err}"),
                );
                return Err(err);
            }
        };

        let initial_status = mic.status();
        let controller = TrayController::new(
            config,
            config::is_autostart_enabled(&config_source),
            initial_status,
        );
        let initial_view = controller.view();

        let resources = Win32Resources {
            hwnd: owned_window.release(),
            config_source,
            hotkey_guard: Some(hotkey_guard),
            mic,
            icons,
            sound: SoundPlayer::new(),
        };

        apply_tray_icon(&resources, NIM_ADD, &initial_view);

        CONTROLLER.with(|cell| *cell.borrow_mut() = Some(controller));
        RESOURCES.with(|cell| *cell.borrow_mut() = Some(resources));

        let mut msg = MSG::default();
        while GetMessageW(&raw mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }

        // Defensive cleanup in case the loop exited without WM_DESTROY.
        teardown_resources();
        Ok(())
    }
}

fn teardown_resources() {
    CONTROLLER.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            *guard = None;
        }
    });
    RESOURCES.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut()
            && let Some(mut res) = guard.take()
        {
            // Unregister hotkey and remove tray icon while HWND is still valid.
            res.hotkey_guard = None;
            remove_tray_icon(res.hwnd);
            // Dropping `res` unregisters COM audio callbacks and stops SoundPlayer.
        }
    });
}

fn apply_tray_icon(
    res: &Win32Resources,
    action: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE,
    view: &TrayView,
) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: res.hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: res.icons.for_state(view.state),
        ..Default::default()
    };
    write_wide_trunc(&view.tooltip, &mut nid.szTip);
    unsafe {
        let _ = Shell_NotifyIconW(action, &raw const nid);
    }
}

fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &raw const nid);
    }
}

fn with_controller<R>(f: impl FnOnce(&mut TrayController) -> R) -> Option<R> {
    CONTROLLER.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

fn with_resources<R>(f: impl FnOnce(&mut Win32Resources) -> R) -> Option<R> {
    RESOURCES.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Executes effects sequentially while holding zero borrows across modal dialogs or `DestroyWindow`.
fn run_effects(mut effects: Vec<TrayEffect>) {
    while !effects.is_empty() {
        let batch = std::mem::take(&mut effects);
        for effect in batch {
            match effect {
                TrayEffect::ToggleMic => {
                    if let Some(status) = with_resources(|res| res.mic.toggle())
                        && let Some(next) = with_controller(|ctrl| ctrl.on_toggle_completed(status))
                    {
                        effects.extend(next);
                    }
                }
                TrayEffect::AddTrayIcon(view) => {
                    let _ = with_resources(|res| apply_tray_icon(res, NIM_ADD, &view));
                }
                TrayEffect::UpdateTrayIcon(view) => {
                    let _ = with_resources(|res| apply_tray_icon(res, NIM_MODIFY, &view));
                }
                TrayEffect::PlayCue(cue) => {
                    let _ = with_resources(|res| res.sound.play(cue));
                }
                TrayEffect::UnregisterHotkey => {
                    let _ = with_resources(|res| {
                        res.hotkey_guard = None;
                    });
                }
                TrayEffect::RegisterHotkey(hotkey) => {
                    let ok = with_resources(|res| {
                        match RegisteredHotkey::register(res.hwnd, HOTKEY_ID, hotkey) {
                            Ok(guard) => {
                                res.hotkey_guard = Some(guard);
                                true
                            }
                            Err(_) => false,
                        }
                    })
                    .unwrap_or(false);
                    if let Some(next) = with_controller(|ctrl| ctrl.on_hotkey_register_result(ok)) {
                        effects.extend(next);
                    }
                }
                TrayEffect::SetAudioScope(scope) => {
                    if let Some(status) = with_resources(|res| {
                        res.mic.set_scope(scope);
                        res.mic.status()
                    }) && let Some(next) =
                        with_controller(|ctrl| ctrl.on_status_observed(status))
                    {
                        effects.extend(next);
                    }
                }
                TrayEffect::PatchConfig(patch) => {
                    let save_res = with_resources(|res| {
                        let path = res.config_source.path();
                        config::apply_config_patch(path, patch)
                            .map_err(|err| (path.display().to_string(), err))
                    });
                    if let Some(Err((path_str, err))) = save_res {
                        effects.push(TrayEffect::ShowError(format!(
                            "Could not save settings to '{path_str}':\n\n{err}"
                        )));
                    }
                }
                TrayEffect::SetAutostart(enable) => {
                    let source = with_resources(|res| res.config_source.clone());
                    if let Some(source) = source {
                        let res = config::set_autostart_enabled(enable, &source);
                        if let Some(next) =
                            with_controller(|ctrl| ctrl.on_autostart_result(enable, res))
                        {
                            effects.extend(next);
                        }
                    }
                }
                TrayEffect::ShowError(msg) => {
                    // Zero RefCell borrows held while MessageBoxW pumps its modal loop.
                    show_error_dialog("hush-rs", &msg);
                }
                TrayEffect::Quit => {
                    let hwnd = with_resources(|res| res.hwnd);
                    if let Some(hwnd) = hwnd {
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                }
            }
        }
    }
}

fn show_context_menu() {
    if MENU_OPEN.replace(true) {
        return;
    }

    // Refresh live autostart flag and audio status, build the menu model, then release
    // all RefCell borrows before entering TrackPopupMenu's nested modal message loop.
    let live_autostart =
        with_resources(|res| config::is_autostart_enabled(&res.config_source)).unwrap_or(false);
    let live_status = with_resources(|res| res.mic.status());
    let hwnd = with_resources(|res| res.hwnd);

    let model = with_controller(|ctrl| {
        ctrl.autostart_enabled = live_autostart;
        if let Some(status) = live_status {
            ctrl.status = status;
        }
        ctrl.menu_model()
    });

    let selected = match (hwnd, model) {
        (Some(hwnd), Some(model)) => display_popup_menu(hwnd, &model),
        _ => None,
    };

    MENU_OPEN.set(false);

    if let Some(cmd) = selected
        && let Some(effects) = with_controller(|ctrl| ctrl.on_menu_command(cmd))
    {
        run_effects(effects);
    }
}

fn display_popup_menu(hwnd: HWND, model: &MenuModel) -> Option<MenuCommand> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;

        append_menu_item(menu, MF_STRING | MF_GRAYED, 0, &model.header);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        append_menu_item(menu, MF_STRING, CMD_TOGGLE, &model.toggle_label);
        append_check_item(menu, CMD_PAUSE_HOTKEY, "Pause Hotkey", model.hotkey_paused);

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        append_check_item(menu, CMD_SOUND, "Sound Feedback", model.sound_enabled);
        append_check_item(menu, CMD_ALL_MICS, "Mute All Microphones", model.all_mics);
        append_check_item(
            menu,
            CMD_AUTOSTART,
            "Start with Windows",
            model.autostart_enabled,
        );

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_menu_item(menu, MF_STRING, CMD_EXIT, "Quit");

        let mut pt = POINT::default();
        let _ = GetCursorPos(&raw mut pt);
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

        MenuCommand::from_id(cmd.0 as usize)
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
            if i32::try_from(wparam.0).ok() == Some(HOTKEY_ID) {
                run_effects(vec![TrayEffect::ToggleMic]);
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_LBUTTONUP => run_effects(vec![TrayEffect::ToggleMic]),
                WM_RBUTTONUP => show_context_menu(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_AUDIO_VOLUME_CHANGED => {
            if let Some(status) = with_resources(|res| res.mic.status())
                && let Some(effects) = with_controller(|ctrl| ctrl.on_status_observed(status))
            {
                run_effects(effects);
            }
            LRESULT(0)
        }
        WM_AUDIO_DEVICES_CHANGED => {
            if let Some(status) = with_resources(|res| {
                res.mic.refresh_endpoints();
                res.mic.status()
            }) && let Some(effects) = with_controller(|ctrl| ctrl.on_status_observed(status))
            {
                run_effects(effects);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // Unregister hotkey, delete tray icon, and release COM callbacks while HWND is valid.
            teardown_resources();
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            let taskbar_msg = TASKBAR_CREATED_MSG.get();
            if taskbar_msg != 0 && msg == taskbar_msg {
                if let Some(effects) = with_controller(|ctrl| ctrl.on_taskbar_recreated()) {
                    run_effects(effects);
                }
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

fn append_check_item(menu: HMENU, id: usize, text: &str, checked: bool) {
    let flags = if checked {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING | MF_UNCHECKED
    };
    append_menu_item(menu, flags, id, text);
}

fn write_wide_trunc(text: &str, buf: &mut [u16]) {
    if buf.is_empty() {
        return;
    }
    let max_units = buf.len() - 1;
    let mut len = 0;
    for unit in text.encode_utf16() {
        if len >= max_units {
            break;
        }
        buf[len] = unit;
        len += 1;
    }
    // Avoid splitting a UTF-16 surrogate pair at the truncation boundary.
    if len > 0 && (0xD800..=0xDBFF).contains(&buf[len - 1]) {
        len -= 1;
    }
    buf[len] = 0;
}

fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn live_status(name: &str, count: usize) -> MicStatus {
        MicStatus {
            state: MicState::Live,
            device_name: Some(name.to_string()),
            device_count: count,
        }
    }

    fn muted_status(name: &str, count: usize) -> MicStatus {
        MicStatus {
            state: MicState::Muted,
            device_name: Some(name.to_string()),
            device_count: count,
        }
    }

    #[test]
    fn toggle_updates_icon_and_plays_matching_chime_when_sound_enabled() {
        let mut ctrl = TrayController::new(AppConfig::default(), false, live_status("Yeti", 1));

        let effects = ctrl.on_toggle_completed(muted_status("Yeti", 1));
        assert_eq!(effects.len(), 2);
        assert_eq!(
            effects[0],
            TrayEffect::UpdateTrayIcon(TrayView {
                state: MicState::Muted,
                tooltip: "Mic: MUTED (Shift+Z)\nYeti".to_string(),
            })
        );
        assert_eq!(effects[1], TrayEffect::PlayCue(Cue::Muted));

        let effects2 = ctrl.on_toggle_completed(live_status("Yeti", 2));
        assert_eq!(
            effects2[0],
            TrayEffect::UpdateTrayIcon(TrayView {
                state: MicState::Live,
                tooltip: "Mic: ON (Shift+Z)\nYeti (+1)".to_string(),
            })
        );
        assert_eq!(effects2[1], TrayEffect::PlayCue(Cue::Unmuted));
    }

    #[test]
    fn pause_hotkey_and_failed_reregister_keep_hotkey_paused() {
        let mut ctrl = TrayController::new(AppConfig::default(), false, live_status("Mic", 1));

        let pause_effects = ctrl.on_menu_command(MenuCommand::PauseHotkey);
        assert_eq!(pause_effects[0], TrayEffect::UnregisterHotkey);
        assert!(ctrl.menu_model().hotkey_paused);
        assert!(ctrl.view().tooltip.contains("Shift+Z paused"));

        let resume_effects = ctrl.on_menu_command(MenuCommand::PauseHotkey);
        assert_eq!(
            resume_effects,
            vec![TrayEffect::RegisterHotkey(Hotkey::DEFAULT)]
        );

        let fail_effects = ctrl.on_hotkey_register_result(false);
        assert!(ctrl.menu_model().hotkey_paused);
        assert!(matches!(
            fail_effects.last(),
            Some(TrayEffect::ShowError(_))
        ));

        let ok_effects = ctrl.on_hotkey_register_result(true);
        assert!(!ctrl.menu_model().hotkey_paused);
        assert_eq!(ok_effects.len(), 1);
    }

    #[test]
    fn toggling_sound_or_scope_patches_only_changed_field_and_pause_does_not_save() {
        let mut ctrl = TrayController::new(AppConfig::default(), false, live_status("Mic", 1));
        assert!(ctrl.menu_model().all_mics);

        let sound_effects = ctrl.on_menu_command(MenuCommand::ToggleSound);
        assert_eq!(
            sound_effects,
            vec![TrayEffect::PatchConfig(ConfigPatch::SoundEnabled(false))]
        );

        // Chime no longer fires while sound is off
        let toggle_effects = ctrl.on_toggle_completed(muted_status("Mic", 1));
        assert_eq!(toggle_effects.len(), 1);

        let scope_effects = ctrl.on_menu_command(MenuCommand::ToggleAllMics);
        assert_eq!(
            scope_effects[0],
            TrayEffect::SetAudioScope(MicScope::DefaultDevices)
        );
        assert_eq!(
            scope_effects[1],
            TrayEffect::PatchConfig(ConfigPatch::Scope(MicScope::DefaultDevices))
        );

        // Pausing hotkey is transient and must NOT patch config.ini
        let pause_effects = ctrl.on_menu_command(MenuCommand::PauseHotkey);
        assert!(
            !pause_effects
                .iter()
                .any(|e| matches!(e, TrayEffect::PatchConfig(_)))
        );
    }

    #[test]
    fn write_wide_trunc_never_splits_utf16_surrogate_pair() {
        // '🎤' is a surrogate pair (2 UTF-16 code units). Buffer of 4 u16s holds at most 3 units + NUL.
        let mut buf = [0u16; 4];
        write_wide_trunc("AB🎤", &mut buf);
        let decoded = String::from_utf16(&buf[..2]).unwrap();
        assert_eq!(decoded, "AB");
        assert_eq!(buf[2], 0);
    }
}
