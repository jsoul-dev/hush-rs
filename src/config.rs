use std::path::Path;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

use crate::audio::MicScope;
use crate::hotkey::Hotkey;

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("MicToggleShiftZ");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub hotkey: Hotkey,
    pub sound_enabled: bool,
    pub scope: MicScope,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: Hotkey::DEFAULT,
            sound_enabled: true,
            scope: MicScope::DefaultDevices,
        }
    }
}

impl AppConfig {
    /// Serializes the live configuration into canonical CLI arguments.
    #[must_use]
    pub fn to_cli_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if self.hotkey != Hotkey::DEFAULT {
            args.push("--hotkey".to_string());
            args.push(self.hotkey.to_arg());
        }
        if !self.sound_enabled {
            args.push("--no-sound".to_string());
        }
        if self.scope == MicScope::AllActiveDevices {
            args.push("--all-mics".to_string());
        }
        args
    }

    /// Builds a Windows `CreateProcess`/`CommandLineToArgvW`-safe startup command line.
    #[must_use]
    pub fn format_run_command(&self, exe_path: &Path) -> String {
        let mut cmd = quote_windows_arg(&exe_path.to_string_lossy());
        for arg in self.to_cli_args() {
            cmd.push(' ');
            cmd.push_str(&quote_windows_arg(&arg));
        }
        cmd
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    RunTray(AppConfig),
    Status(MicScope),
    Toggle(MicScope),
    SetMute(MicScope, bool),
    Help,
}

pub fn parse_args(args: &[String]) -> Result<Action, String> {
    let mut config = AppConfig::default();
    let mut mode: Option<&str> = None;
    let mut tray_only_flag: Option<&str> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Action::Help),
            flag @ ("--status" | "--toggle" | "--mute" | "--unmute") => {
                if let Some(prev) = mode {
                    return Err(format!(
                        "conflicting mode flags '{prev}' and '{flag}'; choose only one"
                    ));
                }
                mode = Some(flag);
            }
            "--no-sound" => {
                config.sound_enabled = false;
                tray_only_flag.get_or_insert("--no-sound");
            }
            "--all-mics" => {
                config.scope = MicScope::AllActiveDevices;
            }
            "--hotkey" => {
                i += 1;
                let spec = args
                    .get(i)
                    .ok_or_else(|| "--hotkey requires a key value (e.g. shift+z)".to_string())?;
                config.hotkey = Hotkey::parse(spec)?;
                tray_only_flag.get_or_insert("--hotkey");
            }
            other => return Err(format!("unknown argument '{other}'")),
        }
        i += 1;
    }

    if let (Some(m), Some(tray_flag)) = (mode, tray_only_flag) {
        return Err(format!("'{tray_flag}' cannot be combined with '{m}'"));
    }

    Ok(match mode {
        Some("--status") => Action::Status(config.scope),
        Some("--toggle") => Action::Toggle(config.scope),
        Some("--mute") => Action::SetMute(config.scope, true),
        Some("--unmute") => Action::SetMute(config.scope, false),
        _ => Action::RunTray(config),
    })
}

/// Quotes one argument following Microsoft's `CommandLineToArgvW` escaping rules.
#[must_use]
pub fn quote_windows_arg(arg: &str) -> String {
    let needs_quotes =
        arg.is_empty() || arg.bytes().any(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'"'));
    if !needs_quotes {
        return arg.to_string();
    }

    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..=(backslashes * 2) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

trait RunKeyStore {
    fn read_value(&self) -> Option<String>;
    fn write_value(&mut self, value: &str) -> Result<(), String>;
    fn delete_value(&mut self) -> Result<(), String>;
}

struct WindowsRunKeyStore;

impl RunKeyStore for WindowsRunKeyStore {
    fn read_value(&self) -> Option<String> {
        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                Some(0),
                KEY_QUERY_VALUE,
                &raw mut hkey,
            )
            .is_err()
            {
                return None;
            }

            let mut byte_len = 0u32;
            let mut value_type = REG_VALUE_TYPE::default();
            let status = RegQueryValueExW(
                hkey,
                VALUE_NAME,
                None,
                Some(&raw mut value_type),
                None,
                Some(&raw mut byte_len),
            );
            if status.is_err() || value_type != REG_SZ || byte_len == 0 {
                let _ = RegCloseKey(hkey);
                return None;
            }

            let word_len = (byte_len as usize).div_ceil(2);
            let mut buf = vec![0u16; word_len];
            let read_ok = RegQueryValueExW(
                hkey,
                VALUE_NAME,
                None,
                Some(&raw mut value_type),
                Some(buf.as_mut_ptr().cast::<u8>()),
                Some(&raw mut byte_len),
            )
            .is_ok();
            let _ = RegCloseKey(hkey);

            if !read_ok {
                return None;
            }
            let actual_words = (byte_len as usize) / 2;
            let trimmed = &buf[..actual_words.min(buf.len())];
            let end = trimmed.iter().position(|&c| c == 0).unwrap_or(trimmed.len());
            Some(String::from_utf16_lossy(&trimmed[..end]))
        }
    }

    fn write_value(&mut self, value: &str) -> Result<(), String> {
        unsafe {
            let mut hkey = HKEY::default();
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &raw mut hkey,
                None,
            )
            .ok()
            .map_err(|e| format!("failed to open Windows Run key: {e}"))?;

            let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes =
                std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
            let result = RegSetValueExW(hkey, VALUE_NAME, Some(0), REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("failed to write Windows Run entry: {e}"));

            let _ = RegCloseKey(hkey);
            result
        }
    }

    fn delete_value(&mut self) -> Result<(), String> {
        unsafe {
            let mut hkey = HKEY::default();
            let open_res = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                Some(0),
                KEY_SET_VALUE,
                &raw mut hkey,
            );
            if open_res == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            open_res
                .ok()
                .map_err(|e| format!("failed to open Windows Run key: {e}"))?;

            let del_res = RegDeleteValueW(hkey, VALUE_NAME);
            let _ = RegCloseKey(hkey);
            if del_res == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            del_res
                .ok()
                .map_err(|e| format!("failed to remove Windows Run entry: {e}"))
        }
    }
}

pub fn is_autostart_enabled() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    autostart_matches_exe(&WindowsRunKeyStore, &exe)
}

pub fn set_autostart_enabled(enable: bool, config: &AppConfig) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to resolve executable path: {e}"))?;
    let mut store = WindowsRunKeyStore;
    apply_autostart(&mut store, enable, &exe, config)
}

fn autostart_matches_exe(store: &dyn RunKeyStore, exe_path: &Path) -> bool {
    let Some(stored) = store.read_value() else {
        return false;
    };
    let expected_prefix = quote_windows_arg(&exe_path.to_string_lossy());
    if stored.eq_ignore_ascii_case(&expected_prefix) {
        return true;
    }
    stored.len() > expected_prefix.len()
        && stored.as_bytes()[expected_prefix.len()] == b' '
        && stored[..expected_prefix.len()].eq_ignore_ascii_case(&expected_prefix)
}

fn apply_autostart(
    store: &mut dyn RunKeyStore,
    enable: bool,
    exe_path: &Path,
    config: &AppConfig,
) -> Result<(), String> {
    if enable {
        let cmd = config.format_run_command(exe_path);
        store.write_value(&cmd)
    } else {
        store.delete_value()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[derive(Default)]
    struct FakeRunKeyStore {
        value: Option<String>,
        fail_write: bool,
    }

    impl RunKeyStore for FakeRunKeyStore {
        fn read_value(&self) -> Option<String> {
            self.value.clone()
        }

        fn write_value(&mut self, value: &str) -> Result<(), String> {
            if self.fail_write {
                return Err("access denied".to_string());
            }
            self.value = Some(value.to_string());
            Ok(())
        }

        fn delete_value(&mut self) -> Result<(), String> {
            self.value = None;
            Ok(())
        }
    }

    #[test]
    fn default_args_run_tray_with_shift_z() {
        let action = parse_args(&[]).unwrap();
        assert_eq!(action, Action::RunTray(AppConfig::default()));
    }

    #[test]
    fn roundtrips_custom_config_through_cli_args() {
        let original = AppConfig {
            hotkey: Hotkey::parse("ctrl+shift+\\").unwrap(),
            sound_enabled: false,
            scope: MicScope::AllActiveDevices,
        };
        let cli_args = original.to_cli_args();
        assert_eq!(
            cli_args,
            vec!["--hotkey", "ctrl+shift+backslash", "--no-sound", "--all-mics"]
        );
        assert_eq!(parse_args(&cli_args).unwrap(), Action::RunTray(original));
    }

    #[test]
    fn rejects_conflicting_modes_and_tray_flags_with_oneshot() {
        assert!(parse_args(&["--status".into(), "--toggle".into()]).is_err());
        assert!(parse_args(&["--status".into(), "--no-sound".into()]).is_err());
        assert!(parse_args(&["--toggle".into(), "--hotkey".into(), "shift+z".into()]).is_err());
        assert_eq!(
            parse_args(&["--toggle".into(), "--all-mics".into()]).unwrap(),
            Action::Toggle(MicScope::AllActiveDevices)
        );
    }

    #[test]
    fn quotes_windows_arguments_safely() {
        assert_eq!(quote_windows_arg("simple"), "simple");
        assert_eq!(
            quote_windows_arg(r"C:\Program Files\Mic Toggle\mic-toggle.exe"),
            r#""C:\Program Files\Mic Toggle\mic-toggle.exe""#
        );
        assert_eq!(quote_windows_arg("has\ttab"), "\"has\ttab\"");
        assert_eq!(quote_windows_arg(r"trailing\"), r"trailing\");
        assert_eq!(quote_windows_arg(r"space trailing\"), r#""space trailing\\""#);
        assert_eq!(quote_windows_arg(r#"a\"b"#), r#""a\\\"b""#);
    }

    #[test]
    fn autostart_persists_live_config_and_checks_exe_match() {
        let mut store = FakeRunKeyStore::default();
        let exe = PathBuf::from(r"C:\Program Files\MicToggle\mic-toggle.exe");
        let other_exe = PathBuf::from(r"C:\Old\mic-toggle.exe");

        assert!(!autostart_matches_exe(&store, &exe));

        let mut cfg = AppConfig::default();
        apply_autostart(&mut store, true, &exe, &cfg).unwrap();
        assert!(autostart_matches_exe(&store, &exe));
        assert!(!autostart_matches_exe(&store, &other_exe));
        assert_eq!(
            store.value.as_deref(),
            Some(r#""C:\Program Files\MicToggle\mic-toggle.exe""#)
        );

        // Updating live settings and re-syncing updates stored command line
        cfg.sound_enabled = false;
        cfg.scope = MicScope::AllActiveDevices;
        apply_autostart(&mut store, true, &exe, &cfg).unwrap();
        assert_eq!(
            store.value.as_deref(),
            Some(r#""C:\Program Files\MicToggle\mic-toggle.exe" --no-sound --all-mics"#)
        );

        apply_autostart(&mut store, false, &exe, &cfg).unwrap();
        assert!(!autostart_matches_exe(&store, &exe));
    }

    #[test]
    fn autostart_propagates_write_errors() {
        let mut store = FakeRunKeyStore {
            value: None,
            fail_write: true,
        };
        let exe = PathBuf::from(r"C:\MicToggle\mic-toggle.exe");
        assert!(apply_autostart(&mut store, true, &exe, &AppConfig::default()).is_err());
    }
}
