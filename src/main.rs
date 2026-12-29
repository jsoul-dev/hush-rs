#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod autostart;
mod config;
mod hotkey;
mod hotkey_dialog;
mod icon;
mod osd;
mod sound;
mod tray;
mod updater;

use std::process::ExitCode;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::Security::{
    CreateWellKnownSid, GetTokenInformation, PSID, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER,
    TokenSessionId, TokenUser, WinMediumLabelSid,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::{
    AddIntegrityLabelToBoundaryDescriptor, AddSIDToBoundaryDescriptor, ClosePrivateNamespace,
    CreateBoundaryDescriptorW, CreatePrivateNamespaceW, DeleteBoundaryDescriptor,
    GetCurrentProcess, OpenProcessToken, PRIVATE_NAMESPACE_FLAG_DESTROY,
};
use windows::core::{PCWSTR, w};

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

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Per-user, per-session, Medium-IL private namespace lock enforcing strictly one tray instance.
///
/// Binding the boundary descriptor to the current process token's `TokenUser` SID, current
/// Windows session ID, and `WinMediumLabelSid` prevents both:
/// - Low-IL sandboxed processes in the same session from squatting the lock, and
/// - Other authenticated users / RDP sessions on the same machine from colliding with it.
struct InstanceLock {
    namespace: HANDLE,
    boundary: HANDLE,
}

impl InstanceLock {
    fn acquire() -> windows::core::Result<Option<Self>> {
        unsafe {
            let (user_sid_buf, session_id) = query_current_user_and_session()?;
            let user_sid = (*user_sid_buf.as_ptr().cast::<TOKEN_USER>()).User.Sid;

            let boundary_name: Vec<u16> = format!("HushRs_Boundary_S{session_id}")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();

            let mut boundary = CreateBoundaryDescriptorW(PCWSTR(boundary_name.as_ptr()), 0);
            if boundary.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }

            if let Err(err) = AddSIDToBoundaryDescriptor(&raw mut boundary, user_sid) {
                DeleteBoundaryDescriptor(boundary);
                return Err(err);
            }

            let mut med_sid_buf = [0u8; SECURITY_MAX_SID_SIZE as usize];
            let mut med_sid_len = SECURITY_MAX_SID_SIZE;
            let med_sid = PSID(med_sid_buf.as_mut_ptr().cast::<core::ffi::c_void>());
            if let Err(err) =
                CreateWellKnownSid(WinMediumLabelSid, None, Some(med_sid), &raw mut med_sid_len)
            {
                DeleteBoundaryDescriptor(boundary);
                return Err(err);
            }

            if let Err(err) = AddIntegrityLabelToBoundaryDescriptor(&raw mut boundary, med_sid) {
                DeleteBoundaryDescriptor(boundary);
                return Err(err);
            }

            let namespace = CreatePrivateNamespaceW(None, boundary.0, w!("HushRsNS"));
            if namespace.is_invalid() {
                let last_err = GetLastError();
                DeleteBoundaryDescriptor(boundary);
                if last_err == ERROR_ALREADY_EXISTS {
                    return Ok(None);
                }
                return Err(windows::core::Error::from_hresult(last_err.to_hresult()));
            }

            Ok(Some(Self {
                namespace,
                boundary,
            }))
        }
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ClosePrivateNamespace(self.namespace, PRIVATE_NAMESPACE_FLAG_DESTROY);
            DeleteBoundaryDescriptor(self.boundary);
        }
    }
}

/// Queries the current process token for its 8-byte-aligned `TOKEN_USER` buffer (holding the
/// user SID) and Windows session ID.
fn query_current_user_and_session() -> windows::core::Result<(Vec<u64>, u32)> {
    unsafe {
        let mut raw_token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut raw_token)?;
        let token = OwnedHandle(raw_token);

        let mut needed = 0u32;
        let _ = GetTokenInformation(token.0, TokenUser, None, 0, &raw mut needed);
        if needed == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let word_count = (needed as usize).div_ceil(std::mem::size_of::<u64>());
        let mut user_buf = vec![0u64; word_count];
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(user_buf.as_mut_ptr().cast::<core::ffi::c_void>()),
            (word_count * std::mem::size_of::<u64>()) as u32,
            &raw mut needed,
        )?;

        let mut session_id = 0u32;
        let mut session_len = std::mem::size_of::<u32>() as u32;
        GetTokenInformation(
            token.0,
            TokenSessionId,
            Some((&raw mut session_id).cast::<core::ffi::c_void>()),
            session_len,
            &raw mut session_len,
        )?;

        Ok((user_buf, session_id))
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
            config_source,
            wait_pid,
        } => {
            if let Some(pid) = wait_pid {
                updater::wait_for_previous_instance(pid);
            }
            updater::cleanup_old_binary();

            let _lock = match InstanceLock::acquire() {
                Ok(Some(lock)) => lock,
                Ok(None) => return ExitCode::SUCCESS, // Already running in this user session.
                Err(err) => {
                    tray::show_error_dialog(
                        "hush-rs",
                        &format!("Failed to initialize single-instance lock: {err}"),
                    );
                    return ExitCode::FAILURE;
                }
            };
            let Ok(_com) = ComGuard::init() else {
                tray::show_error_dialog("hush-rs", "Failed to initialize Windows COM audio.");
                return ExitCode::FAILURE;
            };
            match tray::run(config, config_source) {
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
        "hush-rs — Fast, ultra-lightweight Windows microphone mute toggle\n\
         \n\
         USAGE:\n\
           hush-rs.exe [OPTIONS]\n\
         \n\
         Default (no flags): runs silently in the system tray (single instance) using Shift+Z.\n\
         Settings are saved in %APPDATA%\\hush-rs\\config.ini (Mute All Microphones is ON by default).\n\
         \n\
         OPTIONS:\n\
           --hotkey <KEYS>       Override global hotkey for this run (e.g. shift+z, v, ralt, mouse4)\n\
           --ptt                 Use Push-to-Talk mode for this run\n\
           --toggle-mode         Use Toggle mode for this run (default)\n\
           --sound               Enable mute/unmute audio cue for this run\n\
           --no-sound            Disable mute/unmute audio cue for this run\n\
           --volume <0-100>      Override sound cue volume for this run (default: 50)\n\
           --mute-sound <PATH>   Override mute .wav cue for this run\n\
           --unmute-sound <PATH> Override unmute .wav cue for this run\n\
           --osd                 Show top-left on-screen status overlay for this run (default)\n\
           --no-osd              Hide on-screen status overlay for this run\n\
           --update-check        Check for updates on startup for this run (default)\n\
           --no-update-check     Skip startup update check for this run\n\
           --all-mics            Control all active microphones for this run (default)\n\
           --default-mic         Control only default capture device(s) for this run\n\
           --config <PATH>       Use a custom local config.ini file path\n\
           --status              Print current microphone mute status and exit\n\
           --toggle              Toggle microphone mute once and exit\n\
           --mute                Mute microphone and exit\n\
           --unmute              Unmute microphone and exit\n\
           -h, --help            Show this help message"
    );
}
