use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HMENU, MENU_ITEM_FLAGS, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, PostMessageW, SetForegroundWindow,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
};
use windows::core::PCWSTR;

use crate::hotkey::HotkeyMode;

use super::controller::{MenuCommand, MenuModel};
use super::to_wide_null;

const CMD_CHANGE_HOTKEY: usize = 1002;
const CMD_PAUSE_HOTKEY: usize = 1003;
const CMD_MODE_TOGGLE: usize = 1004;
const CMD_MODE_PTT: usize = 1005;
const CMD_SOUND: usize = 1006;
const CMD_VOL_25: usize = 1007;
const CMD_VOL_50: usize = 1008;
const CMD_VOL_75: usize = 1009;
const CMD_VOL_100: usize = 1010;
const CMD_PICK_MUTE_SOUND: usize = 1011;
const CMD_PICK_UNMUTE_SOUND: usize = 1012;
const CMD_RESET_SOUNDS: usize = 1013;
const CMD_OSD: usize = 1014;
const CMD_ALL_MICS: usize = 1015;
const CMD_AUTOSTART: usize = 1016;
const CMD_CHECK_UPDATES: usize = 1017;
const CMD_TOGGLE_CHECK_UPDATES: usize = 1018;
const CMD_EXIT: usize = 1019;

fn command_from_id(id: usize) -> Option<MenuCommand> {
    match id {
        CMD_CHANGE_HOTKEY => Some(MenuCommand::ChangeHotkey),
        CMD_PAUSE_HOTKEY => Some(MenuCommand::PauseHotkey),
        CMD_MODE_TOGGLE => Some(MenuCommand::SetMode(HotkeyMode::Toggle)),
        CMD_MODE_PTT => Some(MenuCommand::SetMode(HotkeyMode::PushToTalk)),
        CMD_SOUND => Some(MenuCommand::ToggleSound),
        CMD_VOL_25 => Some(MenuCommand::SetVolume(25)),
        CMD_VOL_50 => Some(MenuCommand::SetVolume(50)),
        CMD_VOL_75 => Some(MenuCommand::SetVolume(75)),
        CMD_VOL_100 => Some(MenuCommand::SetVolume(100)),
        CMD_PICK_MUTE_SOUND => Some(MenuCommand::PickMuteSound),
        CMD_PICK_UNMUTE_SOUND => Some(MenuCommand::PickUnmuteSound),
        CMD_RESET_SOUNDS => Some(MenuCommand::ResetSounds),
        CMD_OSD => Some(MenuCommand::ToggleOsd),
        CMD_ALL_MICS => Some(MenuCommand::ToggleAllMics),
        CMD_AUTOSTART => Some(MenuCommand::ToggleAutostart),
        CMD_CHECK_UPDATES => Some(MenuCommand::CheckForUpdates),
        CMD_TOGGLE_CHECK_UPDATES => Some(MenuCommand::ToggleCheckUpdates),
        CMD_EXIT => Some(MenuCommand::Exit),
        _ => None,
    }
}

pub(super) fn display_popup_menu(hwnd: HWND, model: &MenuModel) -> Option<MenuCommand> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;

        // Header: live microphone status
        append_menu_item(menu, MF_STRING | MF_GRAYED, 0, &model.header);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        // Group 1: Mode & Hotkey controls
        if let Ok(mode_menu) = CreatePopupMenu() {
            append_check_item(
                mode_menu,
                CMD_MODE_TOGGLE,
                "Toggle",
                model.mode == HotkeyMode::Toggle,
            );
            append_check_item(
                mode_menu,
                CMD_MODE_PTT,
                "Push-to-Talk",
                model.mode == HotkeyMode::PushToTalk,
            );
            append_submenu(menu, mode_menu, &model.mode_label);
        }
        append_menu_item(
            menu,
            MF_STRING,
            CMD_CHANGE_HOTKEY,
            &model.change_hotkey_label,
        );
        append_check_item(menu, CMD_PAUSE_HOTKEY, "Pause Hotkey", model.hotkey_paused);

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        // Group 2: Audio feedback, overlay, scope & startup
        if let Ok(sound_menu) = CreatePopupMenu() {
            append_check_item(sound_menu, CMD_SOUND, "Sound Feedback", model.sound_enabled);

            if let Ok(vol_menu) = CreatePopupMenu() {
                append_check_item(vol_menu, CMD_VOL_25, "25%", model.sound_volume == 25);
                append_check_item(vol_menu, CMD_VOL_50, "50%", model.sound_volume == 50);
                append_check_item(vol_menu, CMD_VOL_75, "75%", model.sound_volume == 75);
                append_check_item(vol_menu, CMD_VOL_100, "100%", model.sound_volume == 100);
                let vol_label = format!("Volume ({}%)", model.sound_volume);
                append_submenu(sound_menu, vol_menu, &vol_label);
            }

            let _ = AppendMenuW(sound_menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_menu_item(
                sound_menu,
                MF_STRING,
                CMD_PICK_MUTE_SOUND,
                &model.mute_sound_label,
            );
            append_menu_item(
                sound_menu,
                MF_STRING,
                CMD_PICK_UNMUTE_SOUND,
                &model.unmute_sound_label,
            );
            let reset_flags = if model.has_custom_sounds {
                MF_STRING
            } else {
                MF_STRING | MF_GRAYED
            };
            append_menu_item(
                sound_menu,
                reset_flags,
                CMD_RESET_SOUNDS,
                "Reset to Default Sounds",
            );

            append_submenu(menu, sound_menu, &model.sound_label);
        }

        append_check_item(menu, CMD_OSD, "Show On-Screen Status", model.osd_enabled);
        append_check_item(menu, CMD_ALL_MICS, "Mute All Microphones", model.all_mics);
        append_check_item(
            menu,
            CMD_AUTOSTART,
            "Start with Windows",
            model.autostart_enabled,
        );

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        // Footer: updates, version & exit
        if let Ok(updates_menu) = CreatePopupMenu() {
            append_menu_item(
                updates_menu,
                MF_STRING,
                CMD_CHECK_UPDATES,
                "Check for Updates Now…",
            );
            append_check_item(
                updates_menu,
                CMD_TOGGLE_CHECK_UPDATES,
                "Check on Startup",
                model.check_updates,
            );
            append_submenu(menu, updates_menu, "Updates");
        }
        append_menu_item(menu, MF_STRING | MF_GRAYED, 0, &model.version_label);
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

        command_from_id(cmd.0 as usize)
    }
}

fn append_menu_item(menu: HMENU, flags: MENU_ITEM_FLAGS, id: usize, text: &str) {
    let wide = to_wide_null(text);
    unsafe {
        let _ = AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr()));
    }
}

fn append_submenu(parent: HMENU, submenu: HMENU, text: &str) {
    let wide = to_wide_null(text);
    unsafe {
        if AppendMenuW(parent, MF_POPUP, submenu.0 as usize, PCWSTR(wide.as_ptr())).is_err() {
            let _ = DestroyMenu(submenu);
        }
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
