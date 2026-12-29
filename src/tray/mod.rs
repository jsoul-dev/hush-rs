mod controller;
mod menu;

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFY_ICON_MESSAGE,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, IDYES,
    KillTimer, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_YESNO, MSG, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetTimer, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

use crate::audio::{AudioEvent, MicController};
use crate::autostart;
use crate::config::{self, AppConfig, ConfigSource};
use crate::hotkey::{self, HotkeyBinding, HotkeyMode};
use crate::hotkey_dialog;
use crate::icon::TrayIcons;
use crate::osd::OsdOverlay;
use crate::sound::{self, Cue, SoundPlayer};
use crate::updater::{self, ApplyOutcome, ReleaseInfo, SemVer, UpdateCheckOutcome};

use self::controller::{TrayController, TrayEffect, TrayView};

const HOTKEY_ID: i32 = 1;
const TRAY_ICON_ID: u32 = 1;
const TIMER_PTT_RELEASE_ID: usize = 100;
const TIMER_PTT_WATCHDOG_ID: usize = 101;
const PTT_RELEASE_TAIL_MS: u32 = 150;
const PTT_WATCHDOG_MS: u32 = 300;

const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_AUDIO_VOLUME_CHANGED: u32 = WM_APP + 2;
const WM_AUDIO_DEVICES_CHANGED: u32 = WM_APP + 3;
const WM_HOOK_KEY_DOWN: u32 = WM_APP + 4;
const WM_HOOK_KEY_UP: u32 = WM_APP + 5;
const WM_UPDATE_DONE: u32 = WM_APP + 6;

enum UpdateJobOutcome {
    Checked {
        manual: bool,
        result: Result<UpdateCheckOutcome, String>,
    },
    Applied(Result<ApplyOutcome, String>),
}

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

/// RAII guard preventing re-entrant tray clicks or overlapping modal dialogs while a
/// nested modal Win32 message loop (`MessageBoxW`, `GetOpenFileNameW`, hotkey dialog) is active.
struct DialogGuard;

impl DialogGuard {
    fn enter() -> Option<Self> {
        if DIALOG_OPEN.replace(true) {
            None
        } else {
            Some(Self)
        }
    }
}

impl Drop for DialogGuard {
    fn drop(&mut self) {
        DIALOG_OPEN.set(false);
        repost_pending_update_if_any();
    }
}

struct Win32Resources {
    hwnd: HWND,
    config_source: ConfigSource,
    hotkey_guard: Option<HotkeyBinding>,
    mic: MicController,
    icons: TrayIcons,
    sound: SoundPlayer,
    osd: Option<OsdOverlay>,
    update_busy: Arc<AtomicBool>,
    shutting_down: Arc<AtomicBool>,
    update_slot: Arc<Mutex<Option<UpdateJobOutcome>>>,
}

thread_local! {
    static TASKBAR_CREATED_MSG: Cell<u32> = const { Cell::new(0) };
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
    static DIALOG_OPEN: Cell<bool> = const { Cell::new(false) };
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

        let hotkey_guard = match HotkeyBinding::bind(
            hwnd,
            HOTKEY_ID,
            WM_HOOK_KEY_DOWN,
            WM_HOOK_KEY_UP,
            config.hotkey,
            config.mode,
        ) {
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

        let initial_status = if config.mode == HotkeyMode::PushToTalk {
            mic.set_muted(true)
        } else {
            mic.status()
        };

        let sound_player = SoundPlayer::from_config(&config.sound_config());
        let osd = OsdOverlay::create().ok();

        let check_on_startup = config.check_updates;
        let controller = TrayController::new(
            config,
            autostart::is_enabled(&config_source),
            initial_status,
        );
        let initial_view = controller.view();

        let resources = Win32Resources {
            hwnd: owned_window.release(),
            config_source,
            hotkey_guard: Some(hotkey_guard),
            mic,
            icons,
            sound: sound_player,
            osd,
            update_busy: Arc::new(AtomicBool::new(false)),
            shutting_down: Arc::new(AtomicBool::new(false)),
            update_slot: Arc::new(Mutex::new(None)),
        };

        apply_tray_icon(&resources, NIM_ADD, &initial_view);

        CONTROLLER.with(|cell| *cell.borrow_mut() = Some(controller));
        RESOURCES.with(|cell| *cell.borrow_mut() = Some(resources));

        if check_on_startup {
            spawn_update_check(false);
        }

        let mut msg = MSG::default();
        while GetMessageW(&raw mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }

        teardown_resources();
        Ok(())
    }
}

fn teardown_resources() {
    let was_ptt_live = CONTROLLER.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            let ptt_live = guard
                .as_ref()
                .is_some_and(|c| c.ptt_held || c.ptt_release_pending);
            *guard = None;
            ptt_live
        } else {
            false
        }
    });
    RESOURCES.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut()
            && let Some(mut res) = guard.take()
        {
            unsafe {
                let _ = KillTimer(Some(res.hwnd), TIMER_PTT_RELEASE_ID);
                let _ = KillTimer(Some(res.hwnd), TIMER_PTT_WATCHDOG_ID);
            }
            res.shutting_down.store(true, Ordering::Release);
            if was_ptt_live {
                let _ = res.mic.set_muted(true);
            }
            res.osd = None;
            res.hotkey_guard = None;
            remove_tray_icon(res.hwnd);
        }
    });
}

fn apply_tray_icon(res: &Win32Resources, action: NOTIFY_ICON_MESSAGE, view: &TrayView) {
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
                TrayEffect::SetMicMuted { muted, trigger } => {
                    if let Some(status) = with_resources(|res| res.mic.set_muted(muted))
                        && let Some(next) =
                            with_controller(|ctrl| ctrl.on_set_muted_completed(status, trigger))
                    {
                        effects.extend(next);
                    }
                }
                TrayEffect::StartPttReleaseTimer => {
                    let _ = with_resources(|res| unsafe {
                        let _ = SetTimer(
                            Some(res.hwnd),
                            TIMER_PTT_RELEASE_ID,
                            PTT_RELEASE_TAIL_MS,
                            None,
                        );
                    });
                }
                TrayEffect::CancelPttReleaseTimer => {
                    let _ = with_resources(|res| unsafe {
                        let _ = KillTimer(Some(res.hwnd), TIMER_PTT_RELEASE_ID);
                    });
                }
                TrayEffect::StartPttWatchdog => {
                    let _ = with_resources(|res| unsafe {
                        let _ =
                            SetTimer(Some(res.hwnd), TIMER_PTT_WATCHDOG_ID, PTT_WATCHDOG_MS, None);
                    });
                }
                TrayEffect::CancelPttWatchdog => {
                    let _ = with_resources(|res| unsafe {
                        let _ = KillTimer(Some(res.hwnd), TIMER_PTT_WATCHDOG_ID);
                    });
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
                TrayEffect::ReloadSound(cfg) => {
                    let _ = with_resources(|res| res.sound.reload(&cfg));
                }
                TrayEffect::ShowOsd {
                    state,
                    persistent,
                    short_hold,
                } => {
                    let _ = with_resources(|res| {
                        if let Some(osd) = res.osd.as_mut() {
                            osd.show(state, persistent, short_hold);
                        }
                    });
                }
                TrayEffect::HideOsd => {
                    let _ = with_resources(|res| {
                        if let Some(osd) = res.osd.as_mut() {
                            osd.hide();
                        }
                    });
                }
                TrayEffect::UnbindHotkey => {
                    let _ = with_resources(|res| {
                        res.hotkey_guard = None;
                    });
                }
                TrayEffect::BindHotkey { hotkey, mode } => {
                    let ok = with_resources(|res| {
                        res.hotkey_guard = None;
                        match HotkeyBinding::bind(
                            res.hwnd,
                            HOTKEY_ID,
                            WM_HOOK_KEY_DOWN,
                            WM_HOOK_KEY_UP,
                            hotkey,
                            mode,
                        ) {
                            Ok(guard) => {
                                res.hotkey_guard = Some(guard);
                                true
                            }
                            Err(_) => false,
                        }
                    })
                    .unwrap_or(false);
                    if let Some(next) = with_controller(|ctrl| ctrl.on_hotkey_bind_result(ok)) {
                        effects.extend(next);
                    }
                }
                TrayEffect::OpenHotkeyDialog(current) => {
                    let Some(guard) = DialogGuard::enter() else {
                        continue;
                    };
                    let _ = with_resources(|res| {
                        res.hotkey_guard = None;
                    });
                    let picked = hotkey_dialog::show_hotkey_dialog(current);
                    drop(guard);
                    if let Some(next) = with_controller(|ctrl| ctrl.on_hotkey_dialog_result(picked))
                    {
                        effects.extend(next);
                    }
                }
                TrayEffect::PickSoundFile(cue) => {
                    let Some(guard) = DialogGuard::enter() else {
                        continue;
                    };
                    let owner = with_resources(|res| res.hwnd).unwrap_or_default();
                    let title = match cue {
                        Cue::Muted => "Select Mute Sound (.wav)",
                        Cue::Unmuted => "Select Unmute Sound (.wav)",
                    };
                    let chosen = sound::pick_wav_file(owner, title);
                    drop(guard);
                    if let Some(raw_path) = chosen {
                        let validated = config::validate_local_file_path(
                            &raw_path.to_string_lossy(),
                            "sound file",
                        )
                        .and_then(|p| {
                            sound::validate_custom_wav(&p)?;
                            Ok(p)
                        });
                        if let Some(next) =
                            with_controller(|ctrl| ctrl.on_sound_file_picked(cue, validated))
                        {
                            effects.extend(next);
                        }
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
                        let res = autostart::set_enabled(enable, &source);
                        if let Some(next) =
                            with_controller(|ctrl| ctrl.on_autostart_result(enable, res))
                        {
                            effects.extend(next);
                        }
                    }
                }
                TrayEffect::CheckForUpdates { manual } => {
                    spawn_update_check(manual);
                }
                TrayEffect::ShowError(msg) => {
                    let Some(_guard) = DialogGuard::enter() else {
                        continue;
                    };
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
    if DIALOG_OPEN.get() || MENU_OPEN.replace(true) {
        return;
    }

    let live_autostart =
        with_resources(|res| autostart::is_enabled(&res.config_source)).unwrap_or(false);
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
        (Some(hwnd), Some(model)) => menu::display_popup_menu(hwnd, &model),
        _ => None,
    };

    MENU_OPEN.set(false);
    repost_pending_update_if_any();

    if let Some(cmd) = selected
        && let Some(effects) = with_controller(|ctrl| ctrl.on_menu_command(cmd))
    {
        run_effects(effects);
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
            if i32::try_from(wparam.0).ok() == Some(HOTKEY_ID)
                && let Some(effects) = with_controller(TrayController::on_hotkey_down)
            {
                run_effects(effects);
            }
            LRESULT(0)
        }
        WM_HOOK_KEY_DOWN => {
            if let Some(effects) = with_controller(TrayController::on_hotkey_down) {
                run_effects(effects);
            }
            LRESULT(0)
        }
        WM_HOOK_KEY_UP => {
            if let Some(effects) = with_controller(TrayController::on_hotkey_up) {
                run_effects(effects);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_PTT_RELEASE_ID => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_PTT_RELEASE_ID);
                    }
                    if let Some(effects) = with_controller(TrayController::on_ptt_release_timeout) {
                        run_effects(effects);
                    }
                }
                TIMER_PTT_WATCHDOG_ID => {
                    let key_info =
                        with_controller(|ctrl| (ctrl.ptt_held, ctrl.active_hotkey().vk()));
                    if let Some((true, vk)) = key_info
                        && !hotkey::is_vk_physically_down(vk)
                    {
                        HotkeyBinding::reset_hook_down_state();
                        if let Some(effects) =
                            with_controller(TrayController::on_ptt_watchdog_released)
                        {
                            run_effects(effects);
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            if DIALOG_OPEN.get() || MENU_OPEN.get() {
                return LRESULT(0);
            }
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_LBUTTONUP => {
                    if let Some(effects) = with_controller(TrayController::on_manual_toggle) {
                        run_effects(effects);
                    }
                }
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
        WM_UPDATE_DONE => {
            handle_update_notification();
            LRESULT(0)
        }
        WM_DESTROY => {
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
    if len > 0 && (0xD800..=0xDBFF).contains(&buf[len - 1]) {
        len -= 1;
    }
    buf[len] = 0;
}

pub(super) fn to_wide_null(text: &str) -> Vec<u16> {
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

fn show_info_dialog(title: &str, body: &str) {
    let title_w = to_wide_null(title);
    let body_w = to_wide_null(body);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

fn prompt_yes_no_dialog(title: &str, body: &str) -> bool {
    let title_w = to_wide_null(title);
    let body_w = to_wide_null(body);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_YESNO | MB_ICONINFORMATION,
        ) == IDYES
    }
}

fn repost_pending_update_if_any() {
    if DIALOG_OPEN.get() || MENU_OPEN.get() {
        return;
    }
    let pending_hwnd = with_resources(|res| {
        let has_pending = res.update_slot.lock().is_ok_and(|g| g.is_some());
        has_pending.then_some(res.hwnd)
    })
    .flatten();
    if let Some(hwnd) = pending_hwnd {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_UPDATE_DONE, WPARAM(0), LPARAM(0));
        }
    }
}

fn spawn_update_job<F>(thread_name: &str, warn_if_busy: bool, work: F)
where
    F: FnOnce(Option<std::path::PathBuf>, Arc<AtomicBool>) -> UpdateJobOutcome + Send + 'static,
{
    let job = with_resources(|res| {
        if res.update_busy.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some((
            res.hwnd.0 as isize,
            res.config_source
                .custom_path()
                .map(std::path::Path::to_path_buf),
            Arc::clone(&res.update_busy),
            Arc::clone(&res.shutting_down),
            Arc::clone(&res.update_slot),
        ))
    })
    .flatten();

    let Some((hwnd_raw, custom_cfg, busy, shutting_down, slot)) = job else {
        if warn_if_busy && let Some(_guard) = DialogGuard::enter() {
            show_info_dialog(
                "hush-rs — Updates",
                "An update check or download is already in progress.",
            );
        }
        return;
    };

    let busy_err = Arc::clone(&busy);
    let spawned = std::thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(move || {
            let outcome = work(custom_cfg, shutting_down);
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(outcome);
            }
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_UPDATE_DONE, WPARAM(0), LPARAM(0));
            }
        });

    if spawned.is_err() {
        busy_err.store(false, Ordering::Release);
    }
}

fn spawn_update_check(manual: bool) {
    spawn_update_job("hush-update-check", manual, move |_cfg, _shutdown| {
        UpdateJobOutcome::Checked {
            manual,
            result: updater::check_for_updates(),
        }
    });
}

fn spawn_update_apply(release: ReleaseInfo) {
    spawn_update_job(
        "hush-update-apply",
        false,
        move |custom_cfg, shutting_down| {
            UpdateJobOutcome::Applied(updater::download_and_apply_update(
                &release,
                custom_cfg.as_deref(),
                &shutting_down,
            ))
        },
    );
}

fn handle_update_notification() {
    // Defer without draining `update_slot` while a popup menu or modal dialog is open;
    // `repost_pending_update_if_any` will re-trigger once the menu/dialog closes.
    if DIALOG_OPEN.get() || MENU_OPEN.get() {
        return;
    }

    let outcome = with_resources(|res| {
        let taken = res.update_slot.lock().ok()?.take();
        if taken.is_some() {
            res.update_busy.store(false, Ordering::Release);
        }
        taken
    })
    .flatten();
    let Some(outcome) = outcome else {
        return;
    };

    match outcome {
        UpdateJobOutcome::Checked { manual, result } => match result {
            Ok(UpdateCheckOutcome::UpToDate { current }) => {
                if manual && let Some(_guard) = DialogGuard::enter() {
                    show_info_dialog(
                        "hush-rs — Up to Date",
                        &format!("You are running the latest version (hush-rs v{current})."),
                    );
                }
            }
            Ok(UpdateCheckOutcome::Available(release)) => {
                let should_install = if let Some(_guard) = DialogGuard::enter() {
                    let body = format!(
                        "A new version of hush-rs is available!\n\n\
                         Current: v{}\n\
                         Latest:  {}\n\n\
                         Download, verify SHA-256, and install now?",
                        SemVer::current(),
                        release.tag
                    );
                    prompt_yes_no_dialog("hush-rs — Update Available", &body)
                } else {
                    false
                };
                if should_install {
                    spawn_update_apply(release);
                }
            }
            Err(err) => {
                if manual && let Some(_guard) = DialogGuard::enter() {
                    show_error_dialog(
                        "hush-rs — Update Check Failed",
                        &format!("Could not check for updates:\n\n{err}"),
                    );
                }
            }
        },
        UpdateJobOutcome::Applied(Ok(ApplyOutcome::ExitForPortableSwap)) => {
            if let Some(hwnd) = with_resources(|res| res.hwnd) {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
        UpdateJobOutcome::Applied(Ok(ApplyOutcome::SetupWizardLaunched)) => {
            // Leave hush-rs running while the user reviews the Inno Setup wizard; if they click
            // Install, Inno Setup's `CloseApplications` gracefully closes hush-rs.exe via WM_CLOSE.
        }
        UpdateJobOutcome::Applied(Err(err)) => {
            if let Some(_guard) = DialogGuard::enter() {
                show_error_dialog(
                    "hush-rs — Update Failed",
                    &format!("Could not install update:\n\n{err}"),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::write_wide_trunc;

    #[test]
    fn write_wide_trunc_never_splits_utf16_surrogate_pair() {
        let mut buf = [0u16; 3];
        write_wide_trunc("A🎙️B", &mut buf);
        assert_eq!(buf[0], u16::from(b'A'));
        assert_eq!(buf[1], 0);
    }
}
