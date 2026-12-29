use std::path::{Path, PathBuf};

use crate::audio::{MicScope, MicState, MicStatus};
use crate::config::{AppConfig, ConfigPatch};
use crate::hotkey::{Hotkey, HotkeyMode};
use crate::sound::{Cue, SoundConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuCommand {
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
    CheckForUpdates,
    ToggleCheckUpdates,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MuteTrigger {
    PttPress,
    PttRelease,
    ModeSwitch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TrayView {
    pub state: MicState,
    pub tooltip: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MenuModel {
    pub header: String,
    pub mode_label: String,
    pub change_hotkey_label: String,
    pub hotkey_paused: bool,
    pub mode: HotkeyMode,
    pub sound_label: String,
    pub sound_enabled: bool,
    pub sound_volume: u8,
    pub mute_sound_label: String,
    pub unmute_sound_label: String,
    pub has_custom_sounds: bool,
    pub osd_enabled: bool,
    pub all_mics: bool,
    pub autostart_enabled: bool,
    pub check_updates: bool,
    pub version_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TrayEffect {
    ToggleMic,
    SetMicMuted {
        muted: bool,
        trigger: MuteTrigger,
    },
    StartPttReleaseTimer,
    CancelPttReleaseTimer,
    StartPttWatchdog,
    CancelPttWatchdog,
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
    CheckForUpdates {
        manual: bool,
    },
    ShowError(String),
    Quit,
}

/// Pure in-process state machine for the system tray (zero Win32 / COM dependencies).
pub(super) struct TrayController {
    pub config: AppConfig,
    pub hotkey_active: bool,
    pub autostart_enabled: bool,
    pub status: MicStatus,
    pub ptt_held: bool,
    pub ptt_release_pending: bool,
    /// Stores `(previous_hotkey, candidate_hotkey)` while waiting for `BindHotkey` confirmation
    /// after the hotkey capture dialog, so an unbindable hotkey is never written to `config.ini`.
    pending_hotkey_save: Option<(Hotkey, Hotkey)>,
}

impl TrayController {
    pub(super) fn new(
        config: AppConfig,
        autostart_enabled: bool,
        initial_status: MicStatus,
    ) -> Self {
        Self {
            config,
            hotkey_active: true,
            autostart_enabled,
            status: initial_status,
            ptt_held: false,
            ptt_release_pending: false,
            pending_hotkey_save: None,
        }
    }

    pub(super) fn active_hotkey(&self) -> Hotkey {
        self.config.hotkey
    }

    pub(super) fn view(&self) -> TrayView {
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

    pub(super) fn menu_model(&self) -> MenuModel {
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

        let mode_label = match self.config.mode {
            HotkeyMode::Toggle => "Mode (Toggle)".to_string(),
            HotkeyMode::PushToTalk => "Mode (Push-to-Talk)".to_string(),
        };
        let sound_label = if self.config.sound_enabled {
            format!("Sound ({}%)", self.config.sound_volume)
        } else {
            "Sound (Off)".to_string()
        };

        MenuModel {
            header,
            mode_label,
            change_hotkey_label: format!("Hotkey: {}…", self.config.hotkey.display()),
            hotkey_paused: !self.hotkey_active,
            mode: self.config.mode,
            sound_label,
            sound_enabled: self.config.sound_enabled,
            sound_volume: self.config.sound_volume,
            mute_sound_label: format_sound_item_label(
                "Mute Sound",
                self.config.mute_sound.as_deref(),
            ),
            unmute_sound_label: format_sound_item_label(
                "Unmute Sound",
                self.config.unmute_sound.as_deref(),
            ),
            has_custom_sounds: self.config.mute_sound.is_some()
                || self.config.unmute_sound.is_some(),
            osd_enabled: self.config.osd_enabled,
            all_mics: self.config.scope == MicScope::AllActiveDevices,
            autostart_enabled: self.autostart_enabled,
            check_updates: self.config.check_updates,
            version_label: format!("hush-rs v{}", env!("CARGO_PKG_VERSION")),
        }
    }

    pub(super) fn on_hotkey_down(&mut self) -> Vec<TrayEffect> {
        if !self.hotkey_active {
            return Vec::new();
        }
        match self.config.mode {
            HotkeyMode::Toggle => self.on_manual_toggle(),
            HotkeyMode::PushToTalk => {
                if self.ptt_held {
                    return Vec::new();
                }
                self.ptt_held = true;
                if self.ptt_release_pending && self.status.state == MicState::Live {
                    // Key pressed again during the 150 ms release tail while still live:
                    // keep talking seamlessly without re-playing the unmute chime.
                    self.ptt_release_pending = false;
                    let mut effects = vec![
                        TrayEffect::CancelPttReleaseTimer,
                        TrayEffect::StartPttWatchdog,
                    ];
                    if self.config.osd_enabled {
                        effects.push(TrayEffect::ShowOsd {
                            state: self.status.state,
                            persistent: true,
                            short_hold: false,
                        });
                    }
                    return effects;
                }
                self.ptt_release_pending = false;
                vec![
                    TrayEffect::CancelPttReleaseTimer,
                    TrayEffect::StartPttWatchdog,
                    TrayEffect::SetMicMuted {
                        muted: false,
                        trigger: MuteTrigger::PttPress,
                    },
                ]
            }
        }
    }

    pub(super) fn on_hotkey_up(&mut self) -> Vec<TrayEffect> {
        if self.config.mode != HotkeyMode::PushToTalk || !self.ptt_held {
            return Vec::new();
        }
        self.ptt_held = false;
        self.ptt_release_pending = true;
        vec![
            TrayEffect::CancelPttWatchdog,
            TrayEffect::StartPttReleaseTimer,
        ]
    }

    /// Invoked by the PTT watchdog when Windows reports the key is no longer physically held
    /// (recovering cleanly if UIPI/UAC/Lock Screen dropped `WM_KEYUP`).
    pub(super) fn on_ptt_watchdog_released(&mut self) -> Vec<TrayEffect> {
        self.on_hotkey_up()
    }

    pub(super) fn on_ptt_release_timeout(&mut self) -> Vec<TrayEffect> {
        if !self.ptt_release_pending || self.ptt_held {
            return Vec::new();
        }
        self.ptt_release_pending = false;
        vec![TrayEffect::SetMicMuted {
            muted: true,
            trigger: MuteTrigger::PttRelease,
        }]
    }

    pub(super) fn on_manual_toggle(&mut self) -> Vec<TrayEffect> {
        let mut effects = Vec::new();
        if self.ptt_held || self.ptt_release_pending {
            self.ptt_held = false;
            self.ptt_release_pending = false;
            effects.push(TrayEffect::CancelPttWatchdog);
            effects.push(TrayEffect::CancelPttReleaseTimer);
        }
        effects.push(TrayEffect::ToggleMic);
        effects
    }

    pub(super) fn on_toggle_completed(&mut self, new_status: MicStatus) -> Vec<TrayEffect> {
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

    pub(super) fn on_set_muted_completed(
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

    pub(super) fn on_status_observed(&mut self, status: MicStatus) -> Vec<TrayEffect> {
        self.status = status;
        vec![TrayEffect::UpdateTrayIcon(self.view())]
    }

    pub(super) fn on_taskbar_recreated(&self) -> Vec<TrayEffect> {
        vec![TrayEffect::AddTrayIcon(self.view())]
    }

    pub(super) fn on_menu_command(&mut self, cmd: MenuCommand) -> Vec<TrayEffect> {
        match cmd {
            MenuCommand::ChangeHotkey => {
                let mut effects = Vec::new();
                if self.ptt_held || self.ptt_release_pending {
                    self.ptt_held = false;
                    self.ptt_release_pending = false;
                    effects.push(TrayEffect::CancelPttWatchdog);
                    effects.push(TrayEffect::CancelPttReleaseTimer);
                    effects.push(TrayEffect::SetMicMuted {
                        muted: true,
                        trigger: MuteTrigger::ModeSwitch,
                    });
                }
                effects.push(TrayEffect::OpenHotkeyDialog(self.config.hotkey));
                effects
            }
            MenuCommand::PauseHotkey => {
                if self.hotkey_active {
                    self.hotkey_active = false;
                    let mut effects = vec![
                        TrayEffect::UnbindHotkey,
                        TrayEffect::CancelPttWatchdog,
                        TrayEffect::CancelPttReleaseTimer,
                    ];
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
                    TrayEffect::CancelPttWatchdog,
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
                    TrayEffect::PatchConfig(ConfigPatch::ResetSounds),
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
            MenuCommand::CheckForUpdates => vec![TrayEffect::CheckForUpdates { manual: true }],
            MenuCommand::ToggleCheckUpdates => {
                self.config.check_updates = !self.config.check_updates;
                vec![TrayEffect::PatchConfig(ConfigPatch::CheckUpdates(
                    self.config.check_updates,
                ))]
            }
            MenuCommand::Exit => vec![TrayEffect::Quit],
        }
    }

    pub(super) fn on_hotkey_dialog_result(&mut self, picked: Option<Hotkey>) -> Vec<TrayEffect> {
        let mut effects = Vec::new();
        if let Some(new_hk) = picked
            && new_hk != self.config.hotkey
        {
            if self.hotkey_active {
                // Persist only after `BindHotkey` succeeds so an unbindable shortcut is never
                // saved to `config.ini`.
                self.pending_hotkey_save = Some((self.config.hotkey, new_hk));
                self.config.hotkey = new_hk;
            } else {
                self.config.hotkey = new_hk;
                effects.push(TrayEffect::PatchConfig(ConfigPatch::Hotkey(new_hk)));
            }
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

    pub(super) fn on_sound_file_picked(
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

    pub(super) fn on_hotkey_bind_result(&mut self, ok: bool) -> Vec<TrayEffect> {
        if ok {
            self.hotkey_active = true;
            let mut effects = vec![TrayEffect::UpdateTrayIcon(self.view())];
            if let Some((_, new_hk)) = self.pending_hotkey_save.take() {
                effects.push(TrayEffect::PatchConfig(ConfigPatch::Hotkey(new_hk)));
            }
            effects
        } else if let Some((prev_hk, failed_hk)) = self.pending_hotkey_save.take() {
            // Roll back to the previous working hotkey and re-bind it rather than saving an
            // unbindable shortcut to `config.ini`.
            self.config.hotkey = prev_hk;
            vec![
                TrayEffect::BindHotkey {
                    hotkey: prev_hk,
                    mode: self.config.mode,
                },
                TrayEffect::ShowError(format!(
                    "Could not bind {}. Another app may be using it.\n\nKept previous hotkey ({}).",
                    failed_hk.display(),
                    prev_hk.display()
                )),
            ]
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

    pub(super) fn on_autostart_result(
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
    fn toggle_updates_icon_plays_chime_and_shows_osd_by_default() {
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
    fn ptt_mode_unmutes_on_press_uses_watchdog_and_handles_external_mute_during_tail() {
        let cfg = AppConfig {
            mode: HotkeyMode::PushToTalk,
            osd_enabled: true,
            ..AppConfig::default()
        };
        let mut ctrl = TrayController::new(cfg, false, muted_status("Yeti", 1));

        let down = ctrl.on_hotkey_down();
        assert_eq!(
            down,
            vec![
                TrayEffect::CancelPttReleaseTimer,
                TrayEffect::StartPttWatchdog,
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

        // Release starts tail timer & stops watchdog
        assert_eq!(
            ctrl.on_hotkey_up(),
            vec![
                TrayEffect::CancelPttWatchdog,
                TrayEffect::StartPttReleaseTimer,
            ]
        );

        // If externally muted during the 150 ms tail, re-pressing MUST re-unmute instead of
        // assuming the mic is still live.
        let _ = ctrl.on_status_observed(muted_status("Yeti", 1));
        let repress = ctrl.on_hotkey_down();
        assert!(repress.contains(&TrayEffect::SetMicMuted {
            muted: false,
            trigger: MuteTrigger::PttPress,
        }));

        // Watchdog triggers clean release when key-up is dropped across UIPI
        assert_eq!(
            ctrl.on_ptt_watchdog_released(),
            vec![
                TrayEffect::CancelPttWatchdog,
                TrayEffect::StartPttReleaseTimer,
            ]
        );
        assert_eq!(
            ctrl.on_ptt_release_timeout(),
            vec![TrayEffect::SetMicMuted {
                muted: true,
                trigger: MuteTrigger::PttRelease,
            }]
        );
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
    fn hotkey_dialog_persists_only_after_bind_succeeds_and_rolls_back_on_failure() {
        let mut ctrl = TrayController::new(AppConfig::default(), false, live_status("Mic", 1));
        let v_key = Hotkey::parse("v").unwrap();

        // Dialog selects V -> binds first without patching config yet
        let eff = ctrl.on_hotkey_dialog_result(Some(v_key));
        assert_eq!(
            eff,
            vec![TrayEffect::BindHotkey {
                hotkey: v_key,
                mode: HotkeyMode::Toggle,
            }]
        );

        // Bind fails -> rolls back to Shift+Z and re-binds previous hotkey without saving V
        let fail_eff = ctrl.on_hotkey_bind_result(false);
        assert_eq!(ctrl.config.hotkey, Hotkey::DEFAULT);
        assert!(fail_eff.contains(&TrayEffect::BindHotkey {
            hotkey: Hotkey::DEFAULT,
            mode: HotkeyMode::Toggle,
        }));

        // Bind succeeds -> saves new hotkey to config.ini
        let _ = ctrl.on_hotkey_dialog_result(Some(v_key));
        let ok_eff = ctrl.on_hotkey_bind_result(true);
        assert_eq!(ctrl.config.hotkey, v_key);
        assert!(ok_eff.contains(&TrayEffect::PatchConfig(ConfigPatch::Hotkey(v_key))));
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
    fn volume_reset_sounds_and_osd_use_atomic_single_patches() {
        let mut ctrl = TrayController::new(AppConfig::default(), false, live_status("Mic", 1));

        let vol_eff = ctrl.on_menu_command(MenuCommand::SetVolume(75));
        assert_eq!(ctrl.config.sound_volume, 75);
        assert!(vol_eff.contains(&TrayEffect::PatchConfig(ConfigPatch::SoundVolume(75))));
        assert!(vol_eff.contains(&TrayEffect::PlayCue(Cue::Unmuted)));

        let reset_eff = ctrl.on_menu_command(MenuCommand::ResetSounds);
        assert!(reset_eff.contains(&TrayEffect::PatchConfig(ConfigPatch::ResetSounds)));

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
}
