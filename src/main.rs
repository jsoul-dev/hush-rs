#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod autostart;
mod hotkey;
mod icon;
mod sound;
mod tray;

use std::process::ExitCode;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

use crate::audio::{MicController, MicScope, MicState};
use crate::hotkey::Hotkey;
use crate::tray::AppConfig;

enum Action {
    RunTray(AppConfig),
    Status(MicScope),
    Toggle(MicScope),
    SetMute(MicScope, bool),
    Help,
}

struct ComGuard;

impl ComGuard {
    fn init() -> windows::core::Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

struct InstanceLock(HANDLE);

impl InstanceLock {
    fn acquire() -> Option<Self> {
        unsafe {
            let handle = CreateMutexW(None, false, w!("Local\\MicToggleShiftZ_SingleInstance"))
                .ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return None;
            }
            Some(Self(handle))
        }
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match parse_args(&args) {
        Ok(a) => a,
        Err(err) => {
            attach_parent_console();
            eprintln!("error: {err}\n");
            print_help();
            return ExitCode::FAILURE;
        }
    };

    match action {
        Action::Help => {
            attach_parent_console();
            print_help();
            ExitCode::SUCCESS
        }
        Action::Status(scope) => {
            attach_parent_console();
            run_oneshot(scope, |mic| mic.status())
        }
        Action::Toggle(scope) => {
            attach_parent_console();
            run_oneshot(scope, |mic| mic.toggle())
        }
        Action::SetMute(scope, muted) => {
            attach_parent_console();
            run_oneshot(scope, |mic| mic.set_muted(muted))
        }
        Action::RunTray(config) => {
            let Some(_lock) = InstanceLock::acquire() else {
                // Already running in the system tray; exit quietly.
                return ExitCode::SUCCESS;
            };
            let Ok(_com) = ComGuard::init() else {
                tray::show_error_dialog("Mic Toggle", "Failed to initialize Windows COM audio.");
                return ExitCode::FAILURE;
            };
            match tray::run(config) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            }
        }
    }
}

fn run_oneshot<F>(scope: MicScope, op: F) -> ExitCode
where
    F: FnOnce(&mut MicController) -> crate::audio::MicStatus,
{
    let Ok(_com) = ComGuard::init() else {
        eprintln!("Failed to initialize COM");
        return ExitCode::FAILURE;
    };
    let Ok(mut mic) = MicController::new(scope, None) else {
        eprintln!("Failed to initialize Windows Core Audio");
        return ExitCode::FAILURE;
    };
    let status = op(&mut mic);
    match status.state {
        MicState::Live => {
            if let Some(name) = status.device_name {
                println!("Mic: ON ({name})");
            } else {
                println!("Mic: ON");
            }
            ExitCode::SUCCESS
        }
        MicState::Muted => {
            if let Some(name) = status.device_name {
                println!("Mic: MUTED ({name})");
            } else {
                println!("Mic: MUTED");
            }
            ExitCode::SUCCESS
        }
        MicState::NoDevice => {
            eprintln!("No active microphone found");
            ExitCode::FAILURE
        }
    }
}

fn parse_args(args: &[String]) -> Result<Action, String> {
    let mut hotkey = Hotkey::DEFAULT;
    let mut sound_enabled = true;
    let mut scope = MicScope::DefaultDevices;
    let mut mode: Option<&str> = None;
    let mut startup_args: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Action::Help),
            "--status" => mode = Some("status"),
            "--toggle" => mode = Some("toggle"),
            "--mute" => mode = Some("mute"),
            "--unmute" => mode = Some("unmute"),
            "--no-sound" => {
                sound_enabled = false;
                startup_args.push("--no-sound".to_string());
            }
            "--all-mics" => {
                scope = MicScope::AllActiveDevices;
                startup_args.push("--all-mics".to_string());
            }
            "--hotkey" => {
                i += 1;
                let spec = args
                    .get(i)
                    .ok_or_else(|| "--hotkey requires a key value (e.g. shift+z)".to_string())?;
                hotkey = Hotkey::parse(spec)?;
                startup_args.push("--hotkey".to_string());
                startup_args.push(spec.clone());
            }
            other => return Err(format!("unknown argument '{other}'")),
        }
        i += 1;
    }

    Ok(match mode {
        Some("status") => Action::Status(scope),
        Some("toggle") => Action::Toggle(scope),
        Some("mute") => Action::SetMute(scope, true),
        Some("unmute") => Action::SetMute(scope, false),
        _ => Action::RunTray(AppConfig {
            hotkey,
            sound_enabled,
            scope,
            startup_args,
        }),
    })
}

fn attach_parent_console() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn print_help() {
    println!(
        "mic-toggle — Fast, lightweight Windows microphone mute toggle\n\
         \n\
         USAGE:\n\
           mic-toggle.exe [OPTIONS]\n\
         \n\
         Default (no flags): runs silently in the system tray using Shift+Z to toggle.\n\
         \n\
         OPTIONS:\n\
           --hotkey <KEYS>   Custom global hotkey (default: shift+z)\n\
           --no-sound        Disable mute/unmute audio feedback chime\n\
           --all-mics        Control all active microphones instead of default(s)\n\
           --status          Print current microphone mute status and exit\n\
           --toggle          Toggle microphone mute once and exit\n\
           --mute            Mute microphone and exit\n\
           --unmute          Unmute microphone and exit\n\
           -h, --help        Show this help message"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_args_run_tray_with_shift_z() {
        let action = parse_args(&[]).unwrap();
        match action {
            Action::RunTray(cfg) => {
                assert_eq!(cfg.hotkey, Hotkey::DEFAULT);
                assert!(cfg.sound_enabled);
                assert_eq!(cfg.scope, MicScope::DefaultDevices);
            }
            _ => panic!("expected RunTray"),
        }
    }

    #[test]
    fn parses_custom_flags() {
        let args = vec![
            "--hotkey".into(),
            "ctrl+shift+m".into(),
            "--no-sound".into(),
            "--all-mics".into(),
        ];
        let action = parse_args(&args).unwrap();
        match action {
            Action::RunTray(cfg) => {
                assert_eq!(cfg.hotkey.display(), "Ctrl+Shift+M");
                assert!(!cfg.sound_enabled);
                assert_eq!(cfg.scope, MicScope::AllActiveDevices);
            }
            _ => panic!("expected RunTray"),
        }
    }
}
