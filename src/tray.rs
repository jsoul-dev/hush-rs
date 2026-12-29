use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, HMENU, KillTimer, MB_ICONERROR, MB_OK, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetTimer,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP,
    WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

use crate::audio::{AudioEvent, MicController, MicScope, MicState, MicStatus};
use crate::config::{self, AppConfig, ConfigPatch, ConfigSource};
use crate::hotkey::{Hotkey, HotkeyBinding, HotkeyMode};
use crate::hotkey_dialog;
use crate::icon::TrayIcons;
use crate::osd::OsdOverlay;
use crate::sound::{self, Cue, SoundConfig, SoundPlayer};

const HOTKEY_ID: i32 = 1;
const TRAY_ICON_ID: u32 = 1;
const TIMER_PTT_RELEASE_ID: usize = 100;
const PTT_RELEASE_TAIL_MS: u32 = 150;

const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_AUDIO_VOLUME_CHANGED: u32 = WM_APP + 2;
const WM_AUDIO_DEVICES_CHANGED: u32 = WM_APP + 3;
const WM_HOOK_KEY_DOWN: u32 = WM_APP + 4;
const WM_HOOK_KEY_UP: u32 = WM_APP + 5;

const CMD_TOGGLE: usize = 1001;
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
const CMD_EXIT: usize = 1017;

// ============================================================================
// Pure Tray Controller (zero Win32 / COM calls; fully testable in-process)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuCommand {
    Toggle,
    ChangeHotkey,
    PauseHotkey,
    SetMode(HotkeyMode),
    ToggleSound,
    SetVolume(u8),
    PickMuteSound,
    PickUnmuteSound,
    ResetSounds,
    ToggleOsd,
    ToggleAllMics,
    ToggleAutostart,
    Exit,
}

impl MenuCommand {
    fn from_id(id: usize) -> Option<Self> {
        match id {
            CMD_TOGGLE => Some(Self::Toggle),
            CMD_CHANGE_HOTKEY => Some(Self::ChangeHotkey),
            CMD_PAUSE_HOTKEY => Some(Self::PauseHotkey),
            CMD_MODE_TOGGLE => Some(Self::SetMode(HotkeyMode::Toggle)),
            CMD_MODE_PTT => Some(Self::SetMode(HotkeyMode::PushToTalk)),
            CMD_SOUND => Some(Self::ToggleSound),
            CMD_VOL_25 => Some(Self::SetVolume(25)),
            CMD_VOL_50 => Some(Self::SetVolume(50)),
            CMD_VOL_75 => Some(Self::SetVolume(75)),
            CMD_VOL_100 => Some(Self::SetVolume(100)),
            CMD_PICK_MUTE_SOUND => Some(Self::PickMuteSound),
            CMD_PICK_UNMUTE_SOUND => Some(Self::PickUnmuteSound),
            CMD_RESET_SOUNDS => Some(Self::ResetSounds),
            CMD_OSD => Some(Self::ToggleOsd),
            CMD_ALL_MICS => Some(Self::ToggleAllMics),
            CMD_AUTOSTART => Some(Self::ToggleAutostart),
            CMD_EXIT => Some(Self::Exit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MuteTrigger {
    PttPress,
    PttRelease,
    ModeSwitch,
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
    change_hotkey_label: String,
    hotkey_paused: bool,
    mode: HotkeyMode,
    sound_enabled: bool,
    sound_volume: u8,
    mute_sound_label: String,
    unmute_sound_label: String,
    has_custom_sounds: bool,
    osd_enabled: bool,
    all_mics: bool,
    autostart_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TrayEffect {
    ToggleMic,
    SetMicMuted {
        muted: bool,
        trigger: MuteTrigger,
    },
    StartPttReleaseTimer,
    CancelPttReleaseTimer,
    AddTrayIcon(TrayView),
    UpdateTrayIcon(TrayView),
    PlayCue(Cue),
    ReloadSound(SoundConfig),
    ShowOsd {
        state: MicState,
        persistent: bool,
        short_hold: bool,
    },
    HideOsd,
    UnbindHotkey,
    BindHotkey {
        hotkey: Hotkey,
        mode: HotkeyMode,
    },
    OpenHotkeyDialog(Hotkey),
    PickSoundFile(Cue),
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
    ptt_held: bool,
    ptt_release_pending: bool,
}

impl TrayController {
    fn new(config: AppConfig, autostart_enabled: bool, initial_status: MicStatus) -> Self {
        Self {
            config,
            hotkey_active: true,
            autostart_enabled,
            status: initial_status,
            ptt_held: false,
            ptt_release_pending: false,
        }
    }

    fn view(&self) -> TrayView {
        let state_label = match self.status.state {
            MicState::Live => "Mic: ON",
            MicState::Muted => "Mic: MUTED",
            MicState::NoDevice => "Mic: Not Found",
        };
        let mode_suffix = match self.config.mode {
            HotkeyMode::Toggle => "",
            HotkeyMode::PushToTalk => ", PTT",
        };
        let hotkey_label = if self.hotkey_active {
            format!("{}{mode_suffix}", self.config.hotkey.display())
        } else {
            format!("{} paused{mode_suffix}", self.config.hotkey.display())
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
        let mode_tag = match self.config.mode {
            HotkeyMode::Toggle => "",
            HotkeyMode::PushToTalk => " [PTT]",
        };
        let header = match (&self.status.device_name, self.status.state) {
            (Some(name), MicState::Live) => format!("Mic: ON{mode_tag} — {name}"),
            (Some(name), MicState::Muted) => format!("Mic: MUTED{mode_tag} — {name}"),
            (_, MicState::NoDevice) => "No active microphone found".to_string(),
            (None, MicState::Live) => format!("Mic: ON{mode_tag}"),
            (None, MicState::Muted) => format!("Mic: MUTED{mode_tag}"),
        };

        let mute_sound_label =
            format_sound_item_label("Mute Sound", self.config.mute_sound.as_deref());
        let unmute_sound_label =
            format_sound_item_label("Unmute Sound", self.config.unmute_sound.as_deref());

        MenuModel {
            header,
            toggle_label: format!("Toggle Mic ({})", self.config.hotkey.display()),
            change_hotkey_label: format!("Change Hotkey ({})…", self.config.hotkey.display()),
            hotkey_paused: !self.hotkey_active,
            mode: self.config.mode,
            sound_enabled: self.config.sound_enabled,
            sound_volume: self.config.sound_volume,
            mute_sound_label,
            unmute_sound_label,
            has_custom_sounds: self.config.mute_sound.is_some()
                || self.config.unmute_sound.is_some(),
            osd_enabled: self.config.osd_enabled,
            all_mics: self.config.scope == MicScope::AllActiveDevices,
            autostart_enabled: self.autostart_enabled,
        }
    }

    fn on_hotkey_down(&mut self) -> Vec<TrayEffect> {
        if !self.hotkey_active {
            return Vec::new();
        }
        match self.config.mode {
            HotkeyMode::Toggle => vec![TrayEffect::ToggleMic],
            HotkeyMode::PushToTalk => {
                if self.ptt_held {
                    return Vec::new();
                }
                self.ptt_held = true;
                if self.ptt_release_pending {
                    // Key pressed again within the 150 ms release tail: keep talking seamlessly.
                    self.ptt_release_pending = false;
                    let mut effects = vec![TrayEffect::CancelPttReleaseTimer];
                    if self.config.osd_enabled {
                        effects.push(TrayEffect::ShowOsd {
                            state: self.status.state,
                            persistent: true,
                            short_hold: false,
                        });
                    }
                    return effects;
                }
                vec![
                    TrayEffect::CancelPttReleaseTimer,
                    TrayEffect::SetMicMuted {
                        muted: false,
                        trigger: MuteTrigger::PttPress,
                    },
                ]
            }
        }
    }

    fn on_hotkey_up(&mut self) -> Vec<TrayEffect> {
        if self.config.mode != HotkeyMode::PushToTalk || !self.ptt_held {
            return Vec::new();
        }
        self.ptt_held = false;
        self.ptt_release_pending = true;
        vec![TrayEffect::StartPttReleaseTimer]
    }

    fn on_ptt_release_timeout(&mut self) -> Vec<TrayEffect> {
        if !self.ptt_release_pending || self.ptt_held {
            return Vec::new();
        }
        self.ptt_release_pending = false;
        vec![TrayEffect::SetMicMuted {
            muted: true,
            trigger: MuteTrigger::PttRelease,
        }]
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
        if self.config.osd_enabled {
            effects.push(TrayEffect::ShowOsd {
                state: self.status.state,
                persistent: false,
                short_hold: false,
            });
        }
        effects
    }

    fn on_set_muted_completed(
        &mut self,
        new_status: MicStatus,
        trigger: MuteTrigger,
    ) -> Vec<TrayEffect> {
        self.status = new_status;
        let mut effects = vec![TrayEffect::UpdateTrayIcon(self.view())];
        match trigger {
            MuteTrigger::PttPress => {
                if self.config.sound_enabled && self.status.state == MicState::Live {
                    effects.push(TrayEffect::PlayCue(Cue::Unmuted));
                }
                if self.config.osd_enabled {
                    effects.push(TrayEffect::ShowOsd {
                        state: self.status.state,
                        persistent: self.ptt_held,
                        short_hold: false,
                    });
                }
            }
            MuteTrigger::PttRelease => {
                if self.config.sound_enabled && self.status.state == MicState::Muted {
                    effects.push(TrayEffect::PlayCue(Cue::Muted));
                }
                if self.config.osd_enabled {
                    effects.push(TrayEffect::ShowOsd {
                        state: self.status.state,
                        persistent: false,
                        short_hold: true,
                    });
                }
            }
            MuteTrigger::ModeSwitch => {
                if self.config.osd_enabled {
                    effects.push(TrayEffect::ShowOsd {
                        state: self.status.state,
                        persistent: false,
                        short_hold: true,
                    });
                }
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
            MenuCommand::ChangeHotkey => vec![TrayEffect::OpenHotkeyDialog(self.config.hotkey)],
            MenuCommand::PauseHotkey => {
                if self.hotkey_active {
                    self.hotkey_active = false;
                    let mut effects =
                        vec![TrayEffect::UnbindHotkey, TrayEffect::CancelPttReleaseTimer];
                    if self.ptt_held || self.ptt_release_pending {
                        self.ptt_held = false;
                        self.ptt_release_pending = false;
                        effects.push(TrayEffect::SetMicMuted {
                            muted: true,
                            trigger: MuteTrigger::ModeSwitch,
                        });
                    }
                    effects.push(TrayEffect::UpdateTrayIcon(self.view()));
                    effects
                } else {
                    vec![TrayEffect::BindHotkey {
                        hotkey: self.config.hotkey,
                        mode: self.config.mode,
                    }]
                }
            }
            MenuCommand::SetMode(new_mode) => {
                if self.config.mode == new_mode {
                    return Vec::new();
                }
                self.config.mode = new_mode;
                self.ptt_held = false;
                self.ptt_release_pending = false;

                let mut effects = vec![
                    TrayEffect::CancelPttReleaseTimer,
                    TrayEffect::PatchConfig(ConfigPatch::Mode(new_mode)),
                ];
                if self.hotkey_active {
                    effects.push(TrayEffect::BindHotkey {
                        hotkey: self.config.hotkey,
                        mode: new_mode,
                    });
                }
                if new_mode == HotkeyMode::PushToTalk {
                    effects.push(TrayEffect::SetMicMuted {
                        muted: true,
                        trigger: MuteTrigger::ModeSwitch,
                    });
                } else {
                    effects.push(TrayEffect::UpdateTrayIcon(self.view()));
                }
                effects
            }
            MenuCommand::ToggleSound => {
                self.config.sound_enabled = !self.config.sound_enabled;
                vec![TrayEffect::PatchConfig(ConfigPatch::SoundEnabled(
                    self.config.sound_enabled,
                ))]
            }
            MenuCommand::SetVolume(vol) => {
                let clamped = vol.min(100);
                self.config.sound_volume = clamped;
                let mut effects = vec![
                    TrayEffect::PatchConfig(ConfigPatch::SoundVolume(clamped)),
                    TrayEffect::ReloadSound(self.config.sound_config()),
                ];
                if self.config.sound_enabled {
                    effects.push(TrayEffect::PlayCue(Cue::Unmuted));
                }
                effects
            }
            MenuCommand::PickMuteSound => vec![TrayEffect::PickSoundFile(Cue::Muted)],
            MenuCommand::PickUnmuteSound => vec![TrayEffect::PickSoundFile(Cue::Unmuted)],
            MenuCommand::ResetSounds => {
                self.config.mute_sound = None;
                self.config.unmute_sound = None;
                let mut effects = vec![
                    TrayEffect::PatchConfig(ConfigPatch::MuteSound(None)),
                    TrayEffect::PatchConfig(ConfigPatch::UnmuteSound(None)),
                    TrayEffect::ReloadSound(self.config.sound_config()),
                ];
                if self.config.sound_enabled {
                    effects.push(TrayEffect::PlayCue(Cue::Unmuted));
                }
                effects
            }
            MenuCommand::ToggleOsd => {
                self.config.osd_enabled = !self.config.osd_enabled;
                let mut effects = vec![TrayEffect::PatchConfig(ConfigPatch::OsdEnabled(
                    self.config.osd_enabled,
                ))];
                if self.config.osd_enabled {
                    effects.push(TrayEffect::ShowOsd {
                        state: self.status.state,
                        persistent: false,
                        short_hold: false,
                    });
                } else {
                    effects.push(TrayEffect::HideOsd);
                }
                effects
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

    fn on_hotkey_dialog_result(&mut self, picked: Option<Hotkey>) -> Vec<TrayEffect> {
        let mut effects = Vec::new();
        if let Some(new_hk) = picked
            && new_hk != self.config.hotkey
        {
            self.config.hotkey = new_hk;
            effects.push(TrayEffect::PatchConfig(ConfigPatch::Hotkey(new_hk)));
        }
        if self.hotkey_active {
            effects.push(TrayEffect::BindHotkey {
                hotkey: self.config.hotkey,
                mode: self.config.mode,
            });
        } else {
            effects.push(TrayEffect::UpdateTrayIcon(self.view()));
        }
        effects
    }

    fn on_sound_file_picked(
        &mut self,
        cue: Cue,
        picked: Result<PathBuf, String>,
    ) -> Vec<TrayEffect> {
        match picked {
            Ok(path) => {
                let patch = match cue {
                    Cue::Muted => {
                        self.config.mute_sound = Some(path.clone());
                        ConfigPatch::MuteSound(Some(path))
                    }
                    Cue::Unmuted => {
                        self.config.unmute_sound = Some(path.clone());
                        ConfigPatch::UnmuteSound(Some(path))
                    }
                };
                let mut effects = vec![
                    TrayEffect::PatchConfig(patch),
                    TrayEffect::ReloadSound(self.config.sound_config()),
                ];
                if self.config.sound_enabled {
                    effects.push(TrayEffect::PlayCue(cue));
                }
                effects
            }
            Err(err) => vec![TrayEffect::ShowError(format!(
                "Could not use selected sound file:\n\n{err}"
            ))],
        }
    }

    fn on_hotkey_bind_result(&mut self, ok: bool) -> Vec<TrayEffect> {
        if ok {
            self.hotkey_active = true;
            vec![TrayEffect::UpdateTrayIcon(self.view())]
        } else {
            self.hotkey_active = false;
            vec![
                TrayEffect::UpdateTrayIcon(self.view()),
                TrayEffect::ShowError(format!(
                    "Could not bind {}. Another app may be using it.",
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

fn format_sound_item_label(prefix: &str, path: Option<&Path>) -> String {
    match path.and_then(Path::file_name).and_then(|n| n.to_str()) {
        Some(name) => format!("Set {prefix} ({name})…"),
        None => format!("Set {prefix} (Default)…"),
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
    hotkey_guard: Option<HotkeyBinding>,
    mic: MicController,
    icons: TrayIcons,
    sound: SoundPlayer,
    osd: Option<OsdOverlay>,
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

        // In Push-to-Talk mode, start muted so the mic is never live until the user holds the key.
        // In the default Toggle mode, keep Windows's existing live microphone state untouched.
        let initial_status = if config.mode == HotkeyMode::PushToTalk {
            mic.set_muted(true)
        } else {
            mic.status()
        };

        let sound_player = SoundPlayer::from_config(&config.sound_config());
        let osd = OsdOverlay::create().ok();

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
            sound: sound_player,
            osd,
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
            }
            if was_ptt_live {
                let _ = res.mic.set_muted(true);
            }
            res.osd = None;
            res.hotkey_guard = None;
            remove_tray_icon(res.hwnd);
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
                        // Drop old binding first so RegisterHotKey / hook swaps cleanly.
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
                    if DIALOG_OPEN.replace(true) {
                        continue;
                    }
                    // Unbind active hotkey while capturing so pressing it doesn't toggle the mic.
                    let _ = with_resources(|res| {
                        res.hotkey_guard = None;
                    });
                    let picked = hotkey_dialog::show_hotkey_dialog(current);
                    DIALOG_OPEN.set(false);
                    if let Some(next) = with_controller(|ctrl| ctrl.on_hotkey_dialog_result(picked))
                    {
                        effects.extend(next);
                    }
                }
                TrayEffect::PickSoundFile(cue) => {
                    if DIALOG_OPEN.replace(true) {
                        continue;
                    }
                    let owner = with_resources(|res| res.hwnd).unwrap_or_default();
                    let title = match cue {
                        Cue::Muted => "Select Mute Sound (.wav)",
                        Cue::Unmuted => "Select Unmute Sound (.wav)",
                    };
                    let chosen = hotkey_dialog::pick_wav_file(owner, title);
                    DIALOG_OPEN.set(false);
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
                        let res = config::set_autostart_enabled(enable, &source);
                        if let Some(next) =
                            with_controller(|ctrl| ctrl.on_autostart_result(enable, res))
                        {
                            effects.extend(next);
                        }
                    }
                }
                TrayEffect::ShowError(msg) => {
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
        append_menu_item(
            menu,
            MF_STRING,
            CMD_CHANGE_HOTKEY,
            &model.change_hotkey_label,
        );
        append_check_item(menu, CMD_PAUSE_HOTKEY, "Pause Hotkey", model.hotkey_paused);

        // Mode submenu (Toggle [default] vs Push-to-Talk)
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
            append_submenu(menu, mode_menu, "Mode");
        }

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        // Sound submenu (toggle, volume steps, custom mute/unmute WAVs, reset)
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

            append_submenu(menu, sound_menu, "Sound");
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
            if wparam.0 == TIMER_PTT_RELEASE_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_PTT_RELEASE_ID);
                }
                if let Some(effects) = with_controller(TrayController::on_ptt_release_timeout) {
                    run_effects(effects);
                }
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

fn append_submenu(parent: HMENU, submenu: HMENU, text: &str) {
    let wide = to_wide_null(text);
    unsafe {
        let _ = AppendMenuW(parent, MF_POPUP, submenu.0 as usize, PCWSTR(wide.as_ptr()));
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
        assert_eq!(effects.len(), 3);
        assert_eq!(
            effects[0],
            TrayEffect::UpdateTrayIcon(TrayView {
                state: MicState::Muted,
                tooltip: "Mic: MUTED (Shift+Z)\nYeti".to_string(),
            })
        );
        assert_eq!(effects[1], TrayEffect::PlayCue(Cue::Muted));
        assert_eq!(
            effects[2],
            TrayEffect::ShowOsd {
                state: MicState::Muted,
                persistent: false,
                short_hold: false,
            }
        );

        let effects2 = ctrl.on_toggle_completed(live_status("Yeti", 2));
        assert_eq!(
            effects2[0],
            TrayEffect::UpdateTrayIcon(TrayView {
                state: MicState::Live,
                tooltip: "Mic: ON (Shift+Z)\nYeti (+1)".to_string(),
            })
        );
        assert_eq!(effects2[1], TrayEffect::PlayCue(Cue::Unmuted));
        assert_eq!(
            effects2[2],
            TrayEffect::ShowOsd {
                state: MicState::Live,
                persistent: false,
                short_hold: false,
            }
        );
    }

    #[test]
    fn ptt_mode_unmutes_on_press_delays_release_and_supports_osd() {
        let cfg = AppConfig {
            mode: HotkeyMode::PushToTalk,
            osd_enabled: true,
            ..AppConfig::default()
        };
        let mut ctrl = TrayController::new(cfg, false, muted_status("Yeti", 1));

        // Hold key -> unmute
        let down = ctrl.on_hotkey_down();
        assert_eq!(
            down,
            vec![
                TrayEffect::CancelPttReleaseTimer,
                TrayEffect::SetMicMuted {
                    muted: false,
                    trigger: MuteTrigger::PttPress,
                }
            ]
        );
        let after_press =
            ctrl.on_set_muted_completed(live_status("Yeti", 1), MuteTrigger::PttPress);
        assert!(after_press.contains(&TrayEffect::PlayCue(Cue::Unmuted)));
        assert!(after_press.contains(&TrayEffect::ShowOsd {
            state: MicState::Live,
            persistent: true,
            short_hold: false,
        }));

        // Release key -> starts tail timer (does not mute immediately)
        assert_eq!(ctrl.on_hotkey_up(), vec![TrayEffect::StartPttReleaseTimer]);

        // Re-press during tail -> cancels timer seamlessly without re-playing unmute chime
        let repress = ctrl.on_hotkey_down();
        assert_eq!(
            repress,
            vec![
                TrayEffect::CancelPttReleaseTimer,
                TrayEffect::ShowOsd {
                    state: MicState::Live,
                    persistent: true,
                    short_hold: false,
                }
            ]
        );

        // Release again and let tail timer fire -> mutes + short-hold OSD
        assert_eq!(ctrl.on_hotkey_up(), vec![TrayEffect::StartPttReleaseTimer]);
        assert_eq!(
            ctrl.on_ptt_release_timeout(),
            vec![TrayEffect::SetMicMuted {
                muted: true,
                trigger: MuteTrigger::PttRelease,
            }]
        );
        let after_release =
            ctrl.on_set_muted_completed(muted_status("Yeti", 1), MuteTrigger::PttRelease);
        assert!(after_release.contains(&TrayEffect::PlayCue(Cue::Muted)));
        assert!(after_release.contains(&TrayEffect::ShowOsd {
            state: MicState::Muted,
            persistent: false,
            short_hold: true,
        }));
    }

    #[test]
    fn switching_to_ptt_mutes_mic_rebinds_and_saves_mode() {
        let mut ctrl = TrayController::new(AppConfig::default(), false, live_status("Mic", 1));
        let effects = ctrl.on_menu_command(MenuCommand::SetMode(HotkeyMode::PushToTalk));
        assert!(effects.contains(&TrayEffect::PatchConfig(ConfigPatch::Mode(
            HotkeyMode::PushToTalk
        ))));
        assert!(effects.contains(&TrayEffect::BindHotkey {
            hotkey: Hotkey::DEFAULT,
            mode: HotkeyMode::PushToTalk,
        }));
        assert!(effects.contains(&TrayEffect::SetMicMuted {
            muted: true,
            trigger: MuteTrigger::ModeSwitch,
        }));
    }

    #[test]
    fn hotkey_dialog_result_saves_and_rebinds_single_key() {
        let mut ctrl = TrayController::new(AppConfig::default(), false, live_status("Mic", 1));
        let v_key = Hotkey::parse("v").unwrap();
        let effects = ctrl.on_hotkey_dialog_result(Some(v_key));
        assert_eq!(ctrl.config.hotkey, v_key);
        assert_eq!(
            effects,
            vec![
                TrayEffect::PatchConfig(ConfigPatch::Hotkey(v_key)),
                TrayEffect::BindHotkey {
                    hotkey: v_key,
                    mode: HotkeyMode::Toggle,
                }
            ]
        );
    }

    #[test]
    fn pause_hotkey_and_failed_reregister_keep_hotkey_paused() {
        let mut ctrl = TrayController::new(AppConfig::default(), false, live_status("Mic", 1));

        let pause_effects = ctrl.on_menu_command(MenuCommand::PauseHotkey);
        assert!(!ctrl.hotkey_active);
        assert!(pause_effects.contains(&TrayEffect::UnbindHotkey));

        let resume_effects = ctrl.on_menu_command(MenuCommand::PauseHotkey);
        assert_eq!(
            resume_effects,
            vec![TrayEffect::BindHotkey {
                hotkey: Hotkey::DEFAULT,
                mode: HotkeyMode::Toggle,
            }]
        );

        let fail_effects = ctrl.on_hotkey_bind_result(false);
        assert!(!ctrl.hotkey_active);
        assert!(matches!(fail_effects[0], TrayEffect::UpdateTrayIcon(_)));
        assert!(matches!(fail_effects[1], TrayEffect::ShowError(_)));
    }

    #[test]
    fn volume_custom_sound_and_osd_patch_only_changed_fields() {
        let mut ctrl = TrayController::new(AppConfig::default(), false, live_status("Mic", 1));

        let vol_eff = ctrl.on_menu_command(MenuCommand::SetVolume(75));
        assert_eq!(ctrl.config.sound_volume, 75);
        assert!(vol_eff.contains(&TrayEffect::PatchConfig(ConfigPatch::SoundVolume(75))));
        assert!(vol_eff.contains(&TrayEffect::PlayCue(Cue::Unmuted)));

        // OSD defaults to ON; toggling turns it OFF, then toggling again turns it back ON.
        let osd_off = ctrl.on_menu_command(MenuCommand::ToggleOsd);
        assert!(!ctrl.config.osd_enabled);
        assert!(osd_off.contains(&TrayEffect::PatchConfig(ConfigPatch::OsdEnabled(false))));
        assert!(osd_off.contains(&TrayEffect::HideOsd));

        let osd_on = ctrl.on_menu_command(MenuCommand::ToggleOsd);
        assert!(ctrl.config.osd_enabled);
        assert!(osd_on.contains(&TrayEffect::PatchConfig(ConfigPatch::OsdEnabled(true))));
        assert!(osd_on.contains(&TrayEffect::ShowOsd {
            state: MicState::Live,
            persistent: false,
            short_hold: false,
        }));
    }

    #[test]
    fn write_wide_trunc_never_splits_utf16_surrogate_pair() {
        let mut buf = [0u16; 3];
        write_wide_trunc("A🎙️B", &mut buf);
        assert_eq!(buf[0], u16::from(b'A'));
        assert_eq!(buf[1], 0);
    }
}
