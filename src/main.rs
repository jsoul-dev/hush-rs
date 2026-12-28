#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod config;
mod hotkey;
mod icon;
mod sound;
mod tray;

use std::process::ExitCode;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::Security::{
    CreateWellKnownSid, PSID, SECURITY_MAX_SID_SIZE, WinAuthenticatedUserSid, WinMediumLabelSid,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::{
    AddIntegrityLabelToBoundaryDescriptor, AddSIDToBoundaryDescriptor, ClosePrivateNamespace,
    CreateBoundaryDescriptorW, CreateMutexW, CreatePrivateNamespaceW, DeleteBoundaryDescriptor,
    PRIVATE_NAMESPACE_FLAG_DESTROY,
};
use windows::core::w;

use crate::audio::{MicController, MicScope, MicState};
use crate::config::Action;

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

/// Session-scoped, Medium-IL private namespace + mutex lock enforcing strictly one instance.
///
/// Using a boundary descriptor with `WinAuthenticatedUserSid` + `WinMediumLabelSid` prevents
/// Low-Integrity sandboxed processes in the same logon session from pre-creating (squatting)
/// the lock and causing a denial of service.
struct InstanceLock {
    mutex: HANDLE,
    namespace: HANDLE,
    boundary: HANDLE,
}

impl InstanceLock {
    fn acquire() -> windows::core::Result<Option<Self>> {
        unsafe {
            let mut boundary =
                CreateBoundaryDescriptorW(w!("MicToggleShiftZ_Boundary"), 0);
            if boundary.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }

            let mut auth_sid_buf = [0u8; SECURITY_MAX_SID_SIZE as usize];
            let mut auth_sid_len = SECURITY_MAX_SID_SIZE;
            let auth_sid = PSID(auth_sid_buf.as_mut_ptr().cast::<core::ffi::c_void>());
            if let Err(err) = CreateWellKnownSid(
                WinAuthenticatedUserSid,
                None,
                Some(auth_sid),
                &raw mut auth_sid_len,
            ) {
                DeleteBoundaryDescriptor(boundary);
                return Err(err);
            }

            if let Err(err) = AddSIDToBoundaryDescriptor(&raw mut boundary, auth_sid) {
                DeleteBoundaryDescriptor(boundary);
                return Err(err);
            }

            let mut med_sid_buf = [0u8; SECURITY_MAX_SID_SIZE as usize];
            let mut med_sid_len = SECURITY_MAX_SID_SIZE;
            let med_sid = PSID(med_sid_buf.as_mut_ptr().cast::<core::ffi::c_void>());
            if let Err(err) = CreateWellKnownSid(
                WinMediumLabelSid,
                None,
                Some(med_sid),
                &raw mut med_sid_len,
            ) {
                DeleteBoundaryDescriptor(boundary);
                return Err(err);
            }

            if let Err(err) = AddIntegrityLabelToBoundaryDescriptor(&raw mut boundary, med_sid) {
                DeleteBoundaryDescriptor(boundary);
                return Err(err);
            }

            let namespace =
                CreatePrivateNamespaceW(None, boundary.0, w!("MicToggleShiftZNS"));
            if namespace.is_invalid() {
                let last_err = GetLastError();
                DeleteBoundaryDescriptor(boundary);
                if last_err == ERROR_ALREADY_EXISTS {
                    return Ok(None);
                }
                return Err(windows::core::Error::from_hresult(last_err.to_hresult()));
            }

            let mutex = match CreateMutexW(None, true, w!("MicToggleShiftZNS\\SingleInstance")) {
                Ok(h) => h,
                Err(err) => {
                    let _ = ClosePrivateNamespace(namespace, PRIVATE_NAMESPACE_FLAG_DESTROY);
                    DeleteBoundaryDescriptor(boundary);
                    return Err(err);
                }
            };

            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(mutex);
                let _ = ClosePrivateNamespace(namespace, PRIVATE_NAMESPACE_FLAG_DESTROY);
                DeleteBoundaryDescriptor(boundary);
                return Ok(None);
            }

            Ok(Some(Self {
                mutex,
                namespace,
                boundary,
            }))
        }
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.mutex);
            let _ = ClosePrivateNamespace(self.namespace, PRIVATE_NAMESPACE_FLAG_DESTROY);
            DeleteBoundaryDescriptor(self.boundary);
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match config::parse_args(&args) {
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
            run_oneshot(scope, MicController::status)
        }
        Action::Toggle(scope) => {
            attach_parent_console();
            run_oneshot(scope, MicController::toggle)
        }
        Action::SetMute(scope, muted) => {
            attach_parent_console();
            run_oneshot(scope, |mic| mic.set_muted(muted))
        }
        Action::RunTray {
            config,
            config_path,
            custom_config,
        } => {
            let _lock = match InstanceLock::acquire() {
                Ok(Some(lock)) => lock,
                Ok(None) => return ExitCode::SUCCESS, // Already running in the system tray.
                Err(err) => {
                    tray::show_error_dialog(
                        "Mic Toggle",
                        &format!("Failed to initialize single-instance lock: {err}"),
                    );
                    return ExitCode::FAILURE;
                }
            };
            let Ok(_com) = ComGuard::init() else {
                tray::show_error_dialog("Mic Toggle", "Failed to initialize Windows COM audio.");
                return ExitCode::FAILURE;
            };
            match tray::run(config, config_path, custom_config) {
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
    let label = match status.state {
        MicState::Live => "ON",
        MicState::Muted => "MUTED",
        MicState::NoDevice => {
            eprintln!("No active microphone found");
            return ExitCode::FAILURE;
        }
    };

    if let Some(name) = status.device_name {
        println!("Mic: {label} ({name})");
    } else {
        println!("Mic: {label}");
    }
    ExitCode::SUCCESS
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
         Default (no flags): runs silently in the system tray (single instance) using Shift+Z.\n\
         Settings are saved in %APPDATA%\\MicToggle\\config.ini (Mute All Microphones is ON by default).\n\
         \n\
         OPTIONS:\n\
           --hotkey <KEYS>   Override global hotkey for this run (default: shift+z)\n\
           --sound           Enable mute/unmute audio chime for this run\n\
           --no-sound        Disable mute/unmute audio chime for this run\n\
           --all-mics        Control all active microphones for this run (default)\n\
           --default-mic     Control only default capture device(s) for this run\n\
           --config <PATH>   Use a custom config.ini file path\n\
           --status          Print current microphone mute status and exit\n\
           --toggle          Toggle microphone mute once and exit\n\
           --mute            Mute microphone and exit\n\
           --unmute          Unmute microphone and exit\n\
           -h, --help        Show this help message"
    );
}
