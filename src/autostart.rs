use std::path::Path;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows::core::{PCWSTR, w};

use crate::config::{AppConfig, ConfigSource};

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("HushRs");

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
            let end = trimmed
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(trimmed.len());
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
            let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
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

pub fn is_enabled(source: &ConfigSource) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    matches_expected(&WindowsRunKeyStore, &exe, source.custom_path())
}

pub fn set_enabled(enable: bool, source: &ConfigSource) -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("failed to resolve executable path: {e}"))?;
    let mut store = WindowsRunKeyStore;
    apply_autostart(&mut store, enable, &exe, source.custom_path())
}

/// Checks exact (case-insensitive) equality against the canonical Run command (plus the
/// always-quoted form written by Inno Setup for spaceless paths when no custom `--config` is
/// used) so stale pre-`config.ini` flags or mismatched `--config` entries are rejected.
fn matches_expected(
    store: &dyn RunKeyStore,
    exe_path: &Path,
    custom_config_path: Option<&Path>,
) -> bool {
    let Some(stored) = store.read_value() else {
        return false;
    };
    let trimmed = stored.trim();
    let expected = AppConfig::format_run_command(exe_path, custom_config_path);
    if trimmed.eq_ignore_ascii_case(&expected) {
        return true;
    }
    if custom_config_path.is_none() {
        let quoted = format!("\"{}\"", exe_path.to_string_lossy());
        if trimmed.eq_ignore_ascii_case(&quoted) {
            return true;
        }
    }
    false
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
    }

    impl RunKeyStore for FakeRunKeyStore {
        fn read_value(&self) -> Option<String> {
            self.value.clone()
        }

        fn write_value(&mut self, value: &str) -> Result<(), String> {
            self.value = Some(value.to_string());
            Ok(())
        }

        fn delete_value(&mut self) -> Result<(), String> {
            self.value = None;
            Ok(())
        }
    }

    #[test]
    fn autostart_requires_exact_command_match_and_rejects_stale_flags() {
        let exe = Path::new(r"C:\Program Files\hush-rs\hush-rs.exe");
        let mut store = FakeRunKeyStore::default();

        assert!(!matches_expected(&store, exe, None));
        apply_autostart(&mut store, true, exe, None).unwrap();
        assert!(matches_expected(&store, exe, None));
        assert_eq!(
            store.value.as_deref(),
            Some(r#""C:\Program Files\hush-rs\hush-rs.exe""#)
        );

        // Stale pre-config.ini Run command with legacy flags must NOT match as enabled.
        store.value = Some(r#""C:\Program Files\hush-rs\hush-rs.exe" --no-sound"#.to_string());
        assert!(!matches_expected(&store, exe, None));

        // Custom config path requires exact `--config` match.
        let custom = Path::new(r"C:\Users\Demo\my config.ini");
        apply_autostart(&mut store, true, exe, Some(custom)).unwrap();
        assert!(matches_expected(&store, exe, Some(custom)));
        assert!(!matches_expected(&store, exe, None));

        // Inno Setup always quotes the executable path even when there are no spaces.
        let spaceless = Path::new(r"C:\Users\Alice\AppData\Local\Programs\hush-rs\hush-rs.exe");
        store.value = Some(format!("\"{}\"", spaceless.display()));
        assert!(matches_expected(&store, spaceless, None));
        assert!(!matches_expected(&store, spaceless, Some(custom)));

        apply_autostart(&mut store, false, exe, None).unwrap();
        assert!(!matches_expected(&store, exe, None));
    }
}
