use std::fs;
use std::path::{Path, PathBuf};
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
            scope: MicScope::AllActiveDevices,
        }
    }
}

impl AppConfig {
    /// Serializes configuration as a clean, human-editable `config.ini`.
    #[must_use]
    pub fn to_ini(&self) -> String {
        let mute_all = self.scope == MicScope::AllActiveDevices;
        format!(
            "# mic-toggle configuration\n\
             # Changes from the tray menu are saved here automatically.\n\
             # Restart mic-toggle after editing this file manually.\n\
             \n\
             hotkey = {}\n\
             sound_enabled = {}\n\
             mute_all_mics = {}\n",
            self.hotkey.to_arg(),
            self.sound_enabled,
            mute_all
        )
    }

    /// Parses `config.ini` text, falling back to defaults for any missing or invalid entry.
    #[must_use]
    pub fn from_ini(content: &str) -> Self {
        let mut config = Self::default();
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty()
                || line.starts_with('#')
                || line.starts_with(';')
                || (line.starts_with('[') && line.ends_with(']'))
            {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = raw_key.trim().to_ascii_lowercase();
            // Strip optional inline comments after value.
            let val = raw_val
                .split(['#', ';'])
                .next()
                .unwrap_or("")
                .trim();

            match key.as_str() {
                "hotkey" => {
                    if let Ok(hk) = Hotkey::parse(val) {
                        config.hotkey = hk;
                    }
                }
                "sound_enabled" => {
                    if let Some(b) = parse_bool(val) {
                        config.sound_enabled = b;
                    }
                }
                "mute_all_mics" => {
                    if let Some(b) = parse_bool(val) {
                        config.scope = if b {
                            MicScope::AllActiveDevices
                        } else {
                            MicScope::DefaultDevices
                        };
                    }
                }
                _ => {}
            }
        }
        config
    }

    /// Builds a Windows `CreateProcess`/`CommandLineToArgvW`-safe startup command line.
    /// Settings live in `config.ini`, so the Run entry only passes `--config` when customized.
    #[must_use]
    pub fn format_run_command(exe_path: &Path, custom_config_path: Option<&Path>) -> String {
        let mut cmd = quote_windows_arg(&exe_path.to_string_lossy());
        if let Some(cfg_path) = custom_config_path {
            cmd.push_str(" --config ");
            cmd.push_str(&quote_windows_arg(&cfg_path.to_string_lossy()));
        }
        cmd
    }
}

fn parse_bool(val: &str) -> Option<bool> {
    match val.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Resolves the default user configuration path: `%APPDATA%\MicToggle\config.ini`.
#[must_use]
pub fn default_config_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA")
        && !appdata.is_empty()
    {
        return PathBuf::from(appdata).join("MicToggle").join("config.ini");
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        return dir.join("config.ini");
    }
    PathBuf::from("config.ini")
}

/// Loads `config.ini` from `path`, returning `AppConfig::default()` if absent or unreadable.
#[must_use]
pub fn load_config(path: &Path) -> AppConfig {
    fs::read_to_string(path).map_or_else(|_| AppConfig::default(), |s| AppConfig::from_ini(&s))
}

/// Saves `config` to `path` using a sibling temp file and rename where possible.
pub fn save_config(path: &Path, config: &AppConfig) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create config directory '{}': {e}", parent.display()))?;
    }

    let payload = config.to_ini();
    let tmp_path = path.with_extension("ini.tmp");
    fs::write(&tmp_path, &payload)
        .map_err(|e| format!("failed to write temporary config '{}': {e}", tmp_path.display()))?;

    if fs::rename(&tmp_path, path).is_err() {
        // Fallback when replacing an existing file on Windows filesystems where rename fails.
        let write_res = fs::write(path, &payload);
        let _ = fs::remove_file(&tmp_path);
        write_res.map_err(|e| format!("failed to save config '{}': {e}", path.display()))?;
    }

    Ok(())
}

/// Ensures `config.ini` exists on first run with clean defaults without overwriting
/// an existing user file or persisting per-run CLI overrides.
pub fn ensure_config_exists(path: &Path) {
    if !path.exists() {
        let _ = save_config(path, &AppConfig::default());
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    RunTray {
        config: AppConfig,
        config_path: PathBuf,
        custom_config: bool,
    },
    Status(MicScope),
    Toggle(MicScope),
    SetMute(MicScope, bool),
    Help,
}

#[derive(Default)]
struct CliOverrides {
    mode: Option<&'static str>,
    hotkey: Option<Hotkey>,
    sound_enabled: Option<bool>,
    scope: Option<MicScope>,
    config_path: Option<PathBuf>,
    tray_only_flag: Option<&'static str>,
}

/// Parses CLI arguments against the saved `config.ini`.
///
/// Explicit CLI flags override saved settings for the current invocation without overwriting
/// `config.ini`.
pub fn parse_args(args: &[String]) -> Result<Action, String> {
    parse_args_with_loader(args, default_config_path, load_config)
}

fn parse_args_with_loader<D, L>(args: &[String], default_path: D, load: L) -> Result<Action, String>
where
    D: FnOnce() -> PathBuf,
    L: FnOnce(&Path) -> AppConfig,
{
    let mut ov = CliOverrides::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Action::Help),
            "--status" => set_mode(&mut ov.mode, "--status")?,
            "--toggle" => set_mode(&mut ov.mode, "--toggle")?,
            "--mute" => set_mode(&mut ov.mode, "--mute")?,
            "--unmute" => set_mode(&mut ov.mode, "--unmute")?,
            "--sound" => {
                if ov.sound_enabled == Some(false) {
                    return Err("conflicting flags '--no-sound' and '--sound'".to_string());
                }
                ov.sound_enabled = Some(true);
                ov.tray_only_flag.get_or_insert("--sound");
            }
            "--no-sound" => {
                if ov.sound_enabled == Some(true) {
                    return Err("conflicting flags '--sound' and '--no-sound'".to_string());
                }
                ov.sound_enabled = Some(false);
                ov.tray_only_flag.get_or_insert("--no-sound");
            }
            "--all-mics" => {
                if ov.scope == Some(MicScope::DefaultDevices) {
                    return Err("conflicting flags '--default-mic' and '--all-mics'".to_string());
                }
                ov.scope = Some(MicScope::AllActiveDevices);
            }
            "--default-mic" => {
                if ov.scope == Some(MicScope::AllActiveDevices) {
                    return Err("conflicting flags '--all-mics' and '--default-mic'".to_string());
                }
                ov.scope = Some(MicScope::DefaultDevices);
            }
            "--hotkey" => {
                i += 1;
                let spec = args
                    .get(i)
                    .ok_or_else(|| "--hotkey requires a key value (e.g. shift+z)".to_string())?;
                ov.hotkey = Some(Hotkey::parse(spec)?);
                ov.tray_only_flag.get_or_insert("--hotkey");
            }
            "--config" => {
                i += 1;
                let p = args
                    .get(i)
                    .ok_or_else(|| "--config requires a file path".to_string())?;
                if p.trim().is_empty() {
                    return Err("--config path cannot be empty".to_string());
                }
                ov.config_path = Some(PathBuf::from(p));
            }
            other => return Err(format!("unknown argument '{other}'")),
        }
        i += 1;
    }

    if let (Some(m), Some(tray_flag)) = (ov.mode, ov.tray_only_flag) {
        return Err(format!("'{tray_flag}' cannot be combined with '{m}'"));
    }

    let custom_config = ov.config_path.is_some();
    let config_path = ov.config_path.unwrap_or_else(default_path);
    let mut config = load(&config_path);

    if let Some(hk) = ov.hotkey {
        config.hotkey = hk;
    }
    if let Some(sound) = ov.sound_enabled {
        config.sound_enabled = sound;
    }
    if let Some(scope) = ov.scope {
        config.scope = scope;
    }

    Ok(match ov.mode {
        Some("--status") => Action::Status(config.scope),
        Some("--toggle") => Action::Toggle(config.scope),
        Some("--mute") => Action::SetMute(config.scope, true),
        Some("--unmute") => Action::SetMute(config.scope, false),
        _ => Action::RunTray {
            config,
            config_path,
            custom_config,
        },
    })
}

fn set_mode(slot: &mut Option<&'static str>, flag: &'static str) -> Result<(), String> {
    if let Some(prev) = *slot {
        return Err(format!(
            "conflicting mode flags '{prev}' and '{flag}'; choose only one"
        ));
    }
    *slot = Some(flag);
    Ok(())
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

pub fn set_autostart_enabled(enable: bool, custom_config_path: Option<&Path>) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to resolve executable path: {e}"))?;
    let mut store = WindowsRunKeyStore;
    apply_autostart(&mut store, enable, &exe, custom_config_path)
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
    custom_config_path: Option<&Path>,
) -> Result<(), String> {
    if enable {
        let cmd = AppConfig::format_run_command(exe_path, custom_config_path);
        store.write_value(&cmd)
    } else {
        store.delete_value()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn default_config_enables_mute_all_mics() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.hotkey, Hotkey::DEFAULT);
        assert!(cfg.sound_enabled);
        assert_eq!(cfg.scope, MicScope::AllActiveDevices);
    }

    #[test]
    fn roundtrips_config_through_ini_format() {
        let original = AppConfig {
            hotkey: Hotkey::parse("ctrl+shift+\\").unwrap(),
            sound_enabled: false,
            scope: MicScope::DefaultDevices,
        };
        let ini = original.to_ini();
        assert!(ini.contains("hotkey = ctrl+shift+backslash"));
        assert!(ini.contains("sound_enabled = false"));
        assert!(ini.contains("mute_all_mics = false"));
        assert_eq!(AppConfig::from_ini(&ini), original);
    }

    #[test]
    fn ini_parser_handles_comments_sections_and_invalid_values() {
        let raw = "\
            [settings]\n\
            ; comment line\n\
            HOTKEY = Alt + M # inline comment\n\
            sound_enabled = off\n\
            mute_all_mics = invalid_bool\n\
            unknown_key = 123\n\
        ";
        let cfg = AppConfig::from_ini(raw);
        assert_eq!(cfg.hotkey, Hotkey::parse("alt+m").unwrap());
        assert!(!cfg.sound_enabled);
        // Invalid value falls back to default (AllActiveDevices)
        assert_eq!(cfg.scope, MicScope::AllActiveDevices);
    }

    #[test]
    fn cli_flags_override_loaded_config_without_losing_other_saved_fields() {
        let saved = AppConfig {
            hotkey: Hotkey::parse("ctrl+shift+m").unwrap(),
            sound_enabled: false,
            scope: MicScope::DefaultDevices,
        };
        let action = parse_args_with_loader(
            &["--all-mics".into(), "--sound".into()],
            || PathBuf::from("C:\\fake\\config.ini"),
            |_| saved.clone(),
        )
        .unwrap();

        assert_eq!(
            action,
            Action::RunTray {
                config: AppConfig {
                    hotkey: Hotkey::parse("ctrl+shift+m").unwrap(),
                    sound_enabled: true,
                    scope: MicScope::AllActiveDevices,
                },
                config_path: PathBuf::from("C:\\fake\\config.ini"),
                custom_config: false,
            }
        );

        // One-shot CLI inherits saved scope unless overridden
        let status_action = parse_args_with_loader(
            &["--status".into()],
            || PathBuf::from("C:\\fake\\config.ini"),
            |_| saved.clone(),
        )
        .unwrap();
        assert_eq!(status_action, Action::Status(MicScope::DefaultDevices));
    }

    #[test]
    fn rejects_conflicting_modes_and_flags() {
        let loader = |_: &Path| AppConfig::default();
        let def = || PathBuf::from("config.ini");

        assert!(parse_args_with_loader(&["--status".into(), "--toggle".into()], def, loader).is_err());
        assert!(parse_args_with_loader(&["--status".into(), "--no-sound".into()], def, loader).is_err());
        assert!(parse_args_with_loader(&["--sound".into(), "--no-sound".into()], def, loader).is_err());
        assert!(parse_args_with_loader(&["--all-mics".into(), "--default-mic".into()], def, loader).is_err());
        assert!(
            parse_args_with_loader(&["--toggle".into(), "--hotkey".into(), "shift+z".into()], def, loader)
                .is_err()
        );
    }

    #[test]
    fn save_and_load_config_file_roundtrips_on_disk() {
        let dir = std::env::temp_dir().join(format!("mic-toggle-cfg-test-{}", std::process::id()));
        let path = dir.join("config.ini");
        let _ = fs::remove_dir_all(&dir);

        let cfg = AppConfig {
            hotkey: Hotkey::parse("ctrl+alt+f8").unwrap(),
            sound_enabled: false,
            scope: MicScope::DefaultDevices,
        };
        save_config(&path, &cfg).unwrap();
        assert_eq!(load_config(&path), cfg);

        let _ = fs::remove_dir_all(&dir);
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
    fn autostart_checks_exe_match_and_propagates_errors() {
        let mut store = FakeRunKeyStore::default();
        let exe = PathBuf::from(r"C:\Program Files\MicToggle\mic-toggle.exe");
        let other_exe = PathBuf::from(r"C:\Old\mic-toggle.exe");

        apply_autostart(&mut store, true, &exe, None).unwrap();
        assert!(autostart_matches_exe(&store, &exe));
        assert!(!autostart_matches_exe(&store, &other_exe));
        assert_eq!(
            store.value.as_deref(),
            Some(r#""C:\Program Files\MicToggle\mic-toggle.exe""#)
        );

        let custom = PathBuf::from(r"C:\My Configs\mic.ini");
        apply_autostart(&mut store, true, &exe, Some(&custom)).unwrap();
        assert_eq!(
            store.value.as_deref(),
            Some(r#""C:\Program Files\MicToggle\mic-toggle.exe" --config "C:\My Configs\mic.ini""#)
        );

        apply_autostart(&mut store, false, &exe, None).unwrap();
        assert!(!autostart_matches_exe(&store, &exe));

        let mut fail_store = FakeRunKeyStore {
            value: None,
            fail_write: true,
        };
        assert!(apply_autostart(&mut fail_store, true, &exe, None).is_err());
    }
}
