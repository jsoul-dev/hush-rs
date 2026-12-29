use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::audio::MicScope;
use crate::hotkey::{Hotkey, HotkeyMode};
use crate::sound::SoundConfig;

const MAX_CONFIG_BYTES: u64 = 64 * 1024;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    Default(PathBuf),
    Custom(PathBuf),
}

impl ConfigSource {
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Default(p) | Self::Custom(p) => p,
        }
    }

    #[must_use]
    pub fn custom_path(&self) -> Option<&Path> {
        match self {
            Self::Default(_) => None,
            Self::Custom(p) => Some(p),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub hotkey: Hotkey,
    pub mode: HotkeyMode,
    pub sound_enabled: bool,
    pub sound_volume: u8,
    pub mute_sound: Option<PathBuf>,
    pub unmute_sound: Option<PathBuf>,
    pub scope: MicScope,
    pub osd_enabled: bool,
    pub check_updates: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: Hotkey::DEFAULT,
            mode: HotkeyMode::Toggle,
            sound_enabled: true,
            sound_volume: 50,
            mute_sound: None,
            unmute_sound: None,
            scope: MicScope::AllActiveDevices,
            osd_enabled: true,
            check_updates: true,
        }
    }
}

impl AppConfig {
    #[must_use]
    pub fn sound_config(&self) -> SoundConfig {
        SoundConfig {
            volume: self.sound_volume,
            mute_path: self.mute_sound.clone(),
            unmute_path: self.unmute_sound.clone(),
        }
    }

    /// Serializes configuration as a clean, human-editable `config.ini`.
    #[must_use]
    pub fn to_ini(&self) -> String {
        let mute_all = self.scope == MicScope::AllActiveDevices;
        let mute_sound = self
            .mute_sound
            .as_deref()
            .map_or_else(String::new, |p| p.to_string_lossy().into_owned());
        let unmute_sound = self
            .unmute_sound
            .as_deref()
            .map_or_else(String::new, |p| p.to_string_lossy().into_owned());
        format!(
            "# hush-rs configuration\n\
             # Changes from the tray menu are saved here automatically.\n\
             # Restart hush-rs after editing this file manually.\n\
             \n\
             hotkey = {}\n\
             mode = {}\n\
             sound_enabled = {}\n\
             sound_volume = {}\n\
             mute_sound = {}\n\
             unmute_sound = {}\n\
             mute_all_mics = {}\n\
             osd_enabled = {}\n\
             check_updates = {}\n",
            self.hotkey.to_arg(),
            self.mode.to_ini(),
            self.sound_enabled,
            self.sound_volume.min(100),
            mute_sound,
            unmute_sound,
            mute_all,
            self.osd_enabled,
            self.check_updates
        )
    }

    /// Parses `config.ini` text, stripping any leading UTF-8 BOM and falling back to defaults
    /// for missing or invalid entries.
    #[must_use]
    pub fn from_ini(content: &str) -> Self {
        let content = content.strip_prefix('\u{feff}').unwrap_or(content);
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

            match key.as_str() {
                "hotkey" => {
                    let val = strip_inline_comment(raw_val).trim();
                    if let Ok(hk) = Hotkey::parse(val) {
                        config.hotkey = hk;
                    }
                }
                "mode" => {
                    let val = strip_inline_comment(raw_val).trim();
                    if let Some(m) = HotkeyMode::parse(val) {
                        config.mode = m;
                    }
                }
                "sound_enabled" => {
                    let val = strip_inline_comment(raw_val).trim();
                    if let Some(b) = parse_bool(val) {
                        config.sound_enabled = b;
                    }
                }
                "sound_volume" => {
                    let val = strip_inline_comment(raw_val).trim();
                    if let Ok(v) = val.parse::<u8>()
                        && v <= 100
                    {
                        config.sound_volume = v;
                    }
                }
                "mute_sound" => {
                    config.mute_sound = parse_optional_local_path(raw_val);
                }
                "unmute_sound" => {
                    config.unmute_sound = parse_optional_local_path(raw_val);
                }
                "mute_all_mics" => {
                    let val = strip_inline_comment(raw_val).trim();
                    if let Some(b) = parse_bool(val) {
                        config.scope = if b {
                            MicScope::AllActiveDevices
                        } else {
                            MicScope::DefaultDevices
                        };
                    }
                }
                "osd_enabled" => {
                    let val = strip_inline_comment(raw_val).trim();
                    if let Some(b) = parse_bool(val) {
                        config.osd_enabled = b;
                    }
                }
                "check_updates" => {
                    let val = strip_inline_comment(raw_val).trim();
                    if let Some(b) = parse_bool(val) {
                        config.check_updates = b;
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

/// Patch applied to `config.ini` when changing a tray setting so per-run CLI overrides
/// and unedited hand-edited fields are never clobbered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigPatch {
    Hotkey(Hotkey),
    Mode(HotkeyMode),
    SoundEnabled(bool),
    SoundVolume(u8),
    MuteSound(Option<PathBuf>),
    UnmuteSound(Option<PathBuf>),
    ResetSounds,
    Scope(MicScope),
    OsdEnabled(bool),
    CheckUpdates(bool),
}

fn strip_inline_comment(raw: &str) -> &str {
    let mut prev_ws = false;
    for (idx, ch) in raw.char_indices() {
        if ch == '#' || (ch == ';' && prev_ws) {
            return &raw[..idx];
        }
        prev_ws = ch.is_whitespace();
    }
    raw
}

fn parse_optional_local_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed)
        .trim();
    if unquoted.is_empty() {
        return None;
    }
    validate_local_file_path(unquoted, "sound").ok()
}

fn parse_bool(val: &str) -> Option<bool> {
    match val.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Validates and resolves a user-supplied local file path argument.
///
/// Resolves relative paths to absolute paths first, then strictly allowlists only local drive
/// prefixes (`Prefix::Disk` / `Prefix::VerbatimDisk`) so UNC shares, UNC-CWD relative paths,
/// `\\.\` device paths, and `\\?\GLOBALROOT\...` / `\\?\pipe\...` paths are all rejected.
pub fn validate_local_file_path(raw: &str, label: &str) -> Result<PathBuf, String> {
    if raw.trim().is_empty() {
        return Err(format!("{label} path cannot be empty"));
    }
    if raw.chars().any(char::is_control) {
        return Err(format!("{label} path cannot contain control characters"));
    }

    let path = Path::new(raw);
    if path.file_name().is_none() {
        return Err(format!(
            "{label} must point to a file path, not a directory"
        ));
    }

    let abs = std::path::absolute(path)
        .map_err(|e| format!("failed to resolve {label} path '{raw}': {e}"))?;

    let is_local_drive = matches!(
        abs.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    );
    if !is_local_drive {
        return Err(format!(
            "{label} must be a local drive file path (UNC, device, and globalroot paths are not allowed)"
        ));
    }

    Ok(abs)
}

/// Resolves the default user configuration path: `%APPDATA%\hush-rs\config.ini`.
#[must_use]
pub fn default_config_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA")
        && !appdata.is_empty()
    {
        return PathBuf::from(appdata).join("hush-rs").join("config.ini");
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        return dir.join("config.ini");
    }
    PathBuf::from("config.ini")
}

/// Loads `config.ini` from `path` with a 64 KiB read cap and regular-file check.
#[must_use]
pub fn load_config(path: &Path) -> AppConfig {
    let Ok(file) = fs::File::open(path) else {
        return AppConfig::default();
    };
    let Ok(meta) = file.metadata() else {
        return AppConfig::default();
    };
    if !meta.is_file() {
        return AppConfig::default();
    }

    let mut buf = String::new();
    let mut bounded = file.take(MAX_CONFIG_BYTES);
    if bounded.read_to_string(&mut buf).is_err() {
        return AppConfig::default();
    }
    AppConfig::from_ini(&buf)
}

/// Atomically updates only the patched field(s) in `path`, preserving unrelated saved fields
/// and never leaking per-run CLI overrides.
pub fn apply_config_patch(path: &Path, patch: ConfigPatch) -> Result<(), String> {
    let mut persisted = load_config(path);
    match patch {
        ConfigPatch::Hotkey(hk) => persisted.hotkey = hk,
        ConfigPatch::Mode(m) => persisted.mode = m,
        ConfigPatch::SoundEnabled(v) => persisted.sound_enabled = v,
        ConfigPatch::SoundVolume(v) => persisted.sound_volume = v.min(100),
        ConfigPatch::MuteSound(p) => persisted.mute_sound = p,
        ConfigPatch::UnmuteSound(p) => persisted.unmute_sound = p,
        ConfigPatch::ResetSounds => {
            persisted.mute_sound = None;
            persisted.unmute_sound = None;
        }
        ConfigPatch::Scope(s) => persisted.scope = s,
        ConfigPatch::OsdEnabled(v) => persisted.osd_enabled = v,
        ConfigPatch::CheckUpdates(v) => persisted.check_updates = v,
    }
    save_config(path, &persisted)
}

/// Saves `config` atomically using a unique sibling `create_new` temp file and `fs::rename`.
pub fn save_config(path: &Path, config: &AppConfig) -> Result<(), String> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(dir) = parent {
        fs::create_dir_all(dir)
            .map_err(|e| format!("failed to create config directory '{}': {e}", dir.display()))?;
    }

    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("invalid config file path '{}'", path.display()))?;

    let payload = config.to_ini();
    let pid = std::process::id();

    let (tmp_path, mut tmp_file) = (0..16)
        .find_map(|_| {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate_name = format!("{base_name}.{pid}.{seq}.tmp");
            let candidate = parent.map_or_else(
                || PathBuf::from(&candidate_name),
                |dir| dir.join(&candidate_name),
            );
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
                .ok()
                .map(|f| (candidate, f))
        })
        .ok_or_else(|| {
            format!(
                "failed to create temporary config file beside '{}'",
                path.display()
            )
        })?;

    if let Err(e) = tmp_file
        .write_all(payload.as_bytes())
        .and_then(|()| tmp_file.sync_all())
    {
        drop(tmp_file);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to write temporary config '{}': {e}",
            tmp_path.display()
        ));
    }
    drop(tmp_file);

    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to replace config '{}': {e}",
            path.display()
        ));
    }

    Ok(())
}

/// Atomically creates `path` with clean defaults if it does not yet exist (`create_new`).
pub fn ensure_config_exists(path: &Path) {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }

    if let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(path) {
        let _ = file.write_all(AppConfig::default().to_ini().as_bytes());
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    RunTray {
        config: AppConfig,
        config_source: ConfigSource,
        wait_pid: Option<u32>,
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
    hotkey_mode: Option<HotkeyMode>,
    sound_enabled: Option<bool>,
    sound_volume: Option<u8>,
    mute_sound: Option<PathBuf>,
    unmute_sound: Option<PathBuf>,
    scope: Option<MicScope>,
    osd_enabled: Option<bool>,
    check_updates: Option<bool>,
    wait_pid: Option<u32>,
    config_path: Option<PathBuf>,
    tray_only_flag: Option<&'static str>,
}

/// Parses CLI arguments against the saved `config.ini`.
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
            "--ptt" => {
                if ov.hotkey_mode == Some(HotkeyMode::Toggle) {
                    return Err("conflicting flags '--toggle-mode' and '--ptt'".to_string());
                }
                ov.hotkey_mode = Some(HotkeyMode::PushToTalk);
                ov.tray_only_flag.get_or_insert("--ptt");
            }
            "--toggle-mode" => {
                if ov.hotkey_mode == Some(HotkeyMode::PushToTalk) {
                    return Err("conflicting flags '--ptt' and '--toggle-mode'".to_string());
                }
                ov.hotkey_mode = Some(HotkeyMode::Toggle);
                ov.tray_only_flag.get_or_insert("--toggle-mode");
            }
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
            "--volume" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| "--volume requires a number from 0 to 100".to_string())?;
                let vol = raw
                    .parse::<u8>()
                    .ok()
                    .filter(|&v| v <= 100)
                    .ok_or_else(|| format!("invalid --volume '{raw}' (expected 0-100)"))?;
                ov.sound_volume = Some(vol);
                ov.tray_only_flag.get_or_insert("--volume");
            }
            "--mute-sound" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| "--mute-sound requires a .wav file path".to_string())?;
                ov.mute_sound = Some(validate_local_file_path(raw, "--mute-sound")?);
                ov.tray_only_flag.get_or_insert("--mute-sound");
            }
            "--unmute-sound" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| "--unmute-sound requires a .wav file path".to_string())?;
                ov.unmute_sound = Some(validate_local_file_path(raw, "--unmute-sound")?);
                ov.tray_only_flag.get_or_insert("--unmute-sound");
            }
            "--osd" => {
                if ov.osd_enabled == Some(false) {
                    return Err("conflicting flags '--no-osd' and '--osd'".to_string());
                }
                ov.osd_enabled = Some(true);
                ov.tray_only_flag.get_or_insert("--osd");
            }
            "--no-osd" => {
                if ov.osd_enabled == Some(true) {
                    return Err("conflicting flags '--osd' and '--no-osd'".to_string());
                }
                ov.osd_enabled = Some(false);
                ov.tray_only_flag.get_or_insert("--no-osd");
            }
            "--update-check" => {
                if ov.check_updates == Some(false) {
                    return Err(
                        "conflicting flags '--no-update-check' and '--update-check'".to_string()
                    );
                }
                ov.check_updates = Some(true);
                ov.tray_only_flag.get_or_insert("--update-check");
            }
            "--no-update-check" => {
                if ov.check_updates == Some(true) {
                    return Err(
                        "conflicting flags '--update-check' and '--no-update-check'".to_string()
                    );
                }
                ov.check_updates = Some(false);
                ov.tray_only_flag.get_or_insert("--no-update-check");
            }
            "--wait-update" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| "--wait-update requires a process ID".to_string())?;
                let pid = raw
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --wait-update PID '{raw}'"))?;
                ov.wait_pid = Some(pid);
                ov.tray_only_flag.get_or_insert("--wait-update");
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
                let raw = args
                    .get(i)
                    .ok_or_else(|| "--config requires a file path".to_string())?;
                ov.config_path = Some(validate_local_file_path(raw, "--config")?);
            }
            other => return Err(format!("unknown argument '{other}'")),
        }
        i += 1;
    }

    if let (Some(m), Some(tray_flag)) = (ov.mode, ov.tray_only_flag) {
        return Err(format!("'{tray_flag}' cannot be combined with '{m}'"));
    }

    let config_source = ov.config_path.map_or_else(
        || ConfigSource::Default(default_path()),
        ConfigSource::Custom,
    );
    let mut config = load(config_source.path());

    if let Some(hk) = ov.hotkey {
        config.hotkey = hk;
    }
    if let Some(hm) = ov.hotkey_mode {
        config.mode = hm;
    }
    if let Some(sound) = ov.sound_enabled {
        config.sound_enabled = sound;
    }
    if let Some(vol) = ov.sound_volume {
        config.sound_volume = vol;
    }
    if let Some(ms) = ov.mute_sound {
        config.mute_sound = Some(ms);
    }
    if let Some(us) = ov.unmute_sound {
        config.unmute_sound = Some(us);
    }
    if let Some(scope) = ov.scope {
        config.scope = scope;
    }
    if let Some(osd) = ov.osd_enabled {
        config.osd_enabled = osd;
    }
    if let Some(cu) = ov.check_updates {
        config.check_updates = cu;
    }

    Ok(match ov.mode {
        Some("--status") => Action::Status(config.scope),
        Some("--toggle") => Action::Toggle(config.scope),
        Some("--mute") => Action::SetMute(config.scope, true),
        Some("--unmute") => Action::SetMute(config.scope, false),
        _ => Action::RunTray {
            config,
            config_source,
            wait_pid: ov.wait_pid,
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
    let needs_quotes = arg.is_empty()
        || arg
            .bytes()
            .any(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'"'));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_matches_expected_defaults() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.hotkey, Hotkey::DEFAULT);
        assert_eq!(cfg.mode, HotkeyMode::Toggle);
        assert!(cfg.sound_enabled);
        assert_eq!(cfg.sound_volume, 50);
        assert!(cfg.mute_sound.is_none());
        assert!(cfg.unmute_sound.is_none());
        assert_eq!(cfg.scope, MicScope::AllActiveDevices);
        assert!(cfg.osd_enabled);
        assert!(cfg.check_updates);
    }

    #[test]
    fn roundtrips_config_through_ini_format() {
        let original = AppConfig {
            hotkey: Hotkey::parse("ctrl+shift+\\").unwrap(),
            mode: HotkeyMode::PushToTalk,
            sound_enabled: false,
            sound_volume: 65,
            mute_sound: Some(PathBuf::from(r"C:\Sounds\mute#1.wav")),
            unmute_sound: Some(PathBuf::from(r"C:\Sounds\unmute;2.wav")),
            scope: MicScope::DefaultDevices,
            osd_enabled: true,
            check_updates: false,
        };
        let ini = original.to_ini();
        assert!(ini.contains("hotkey = ctrl+shift+backslash"));
        assert!(ini.contains("mode = ptt"));
        assert!(ini.contains("sound_enabled = false"));
        assert!(ini.contains("sound_volume = 65"));
        assert!(ini.contains(r"mute_sound = C:\Sounds\mute#1.wav"));
        assert!(ini.contains(r"unmute_sound = C:\Sounds\unmute;2.wav"));
        assert!(ini.contains("mute_all_mics = false"));
        assert!(ini.contains("osd_enabled = true"));
        assert!(ini.contains("check_updates = false"));
        assert_eq!(AppConfig::from_ini(&ini), original);
    }

    #[test]
    fn ini_parser_handles_bom_semicolon_hotkey_comments_and_invalid_values() {
        let raw = "\u{feff}hotkey = ctrl+; ; trailing comment\n\
            mode = ptt # push to talk\n\
            [settings]\n\
            ; full-line comment\n\
            sound_enabled = off # inline comment\n\
            sound_volume = 250\n\
            mute_sound = \\\\attacker\\share\\evil.wav\n\
            unmute_sound = \\\\?\\GLOBALROOT\\Device\\Mup\\attacker\\share\\evil.wav\n\
            mute_all_mics = invalid_bool\n\
            osd_enabled = false\n\
            unknown_key = 123\n";
        let cfg = AppConfig::from_ini(raw);
        assert_eq!(cfg.hotkey, Hotkey::parse("ctrl+;").unwrap());
        assert_eq!(cfg.mode, HotkeyMode::PushToTalk);
        assert!(!cfg.sound_enabled);
        assert_eq!(cfg.sound_volume, 50);
        assert!(cfg.mute_sound.is_none());
        assert!(cfg.unmute_sound.is_none());
        assert_eq!(cfg.scope, MicScope::AllActiveDevices);
        assert!(!cfg.osd_enabled);
    }

    #[test]
    fn cli_flags_override_loaded_config_without_losing_other_saved_fields() {
        let saved = AppConfig {
            hotkey: Hotkey::parse("ctrl+shift+m").unwrap(),
            mode: HotkeyMode::Toggle,
            sound_enabled: false,
            sound_volume: 50,
            mute_sound: None,
            unmute_sound: None,
            scope: MicScope::DefaultDevices,
            osd_enabled: false,
            check_updates: true,
        };
        let action = parse_args_with_loader(
            &[
                "--all-mics".into(),
                "--sound".into(),
                "--ptt".into(),
                "--osd".into(),
                "--no-update-check".into(),
                "--volume".into(),
                "75".into(),
            ],
            || PathBuf::from("C:\\fake\\config.ini"),
            |_| saved.clone(),
        )
        .unwrap();

        assert_eq!(
            action,
            Action::RunTray {
                config: AppConfig {
                    hotkey: Hotkey::parse("ctrl+shift+m").unwrap(),
                    mode: HotkeyMode::PushToTalk,
                    sound_enabled: true,
                    sound_volume: 75,
                    mute_sound: None,
                    unmute_sound: None,
                    scope: MicScope::AllActiveDevices,
                    osd_enabled: true,
                    check_updates: false,
                },
                config_source: ConfigSource::Default(PathBuf::from("C:\\fake\\config.ini")),
                wait_pid: None,
            }
        );

        let status_action = parse_args_with_loader(
            &["--status".into()],
            || PathBuf::from("C:\\fake\\config.ini"),
            |_| saved.clone(),
        )
        .unwrap();
        assert_eq!(status_action, Action::Status(MicScope::DefaultDevices));
    }

    #[test]
    fn rejects_conflicting_flags_and_unsafe_paths_including_globalroot() {
        let loader = |_: &Path| AppConfig::default();
        let def = || PathBuf::from("C:\\fake\\config.ini");

        assert!(
            parse_args_with_loader(&["--status".into(), "--toggle".into()], def, loader).is_err()
        );
        assert!(
            parse_args_with_loader(&["--status".into(), "--no-sound".into()], def, loader).is_err()
        );
        assert!(
            parse_args_with_loader(&["--sound".into(), "--no-sound".into()], def, loader).is_err()
        );
        assert!(
            parse_args_with_loader(&["--ptt".into(), "--toggle-mode".into()], def, loader).is_err()
        );
        assert!(parse_args_with_loader(&["--osd".into(), "--no-osd".into()], def, loader).is_err());
        assert!(parse_args_with_loader(&["--volume".into(), "101".into()], def, loader).is_err());
        assert!(
            parse_args_with_loader(&["--all-mics".into(), "--default-mic".into()], def, loader)
                .is_err()
        );
        assert!(
            parse_args_with_loader(
                &["--toggle".into(), "--hotkey".into(), "shift+z".into()],
                def,
                loader
            )
            .is_err()
        );

        // Strict local-drive allowlist rejects UNC, device namespace, GLOBALROOT, pipes, etc.
        assert!(validate_local_file_path(r"\\attacker\share\config.ini", "--config").is_err());
        assert!(validate_local_file_path(r"\\.\C:\config.ini", "--config").is_err());
        assert!(
            validate_local_file_path(
                r"\\?\GLOBALROOT\Device\Mup\attacker\share\evil.wav",
                "--mute-sound"
            )
            .is_err()
        );
        assert!(validate_local_file_path(r"\\?\pipe\evil.wav", "--mute-sound").is_err());
        assert!(validate_local_file_path("C:\\dir\\bad\n.ini", "--config").is_err());
        assert!(validate_local_file_path("   ", "--config").is_err());

        let resolved = validate_local_file_path("local-test.ini", "--config").unwrap();
        assert!(resolved.is_absolute());
    }

    #[test]
    fn quotes_windows_arguments_safely() {
        assert_eq!(
            quote_windows_arg(r"C:\Tools\hush-rs.exe"),
            r"C:\Tools\hush-rs.exe"
        );
        assert_eq!(
            quote_windows_arg(r"C:\Program Files\hush-rs\hush-rs.exe"),
            r#""C:\Program Files\hush-rs\hush-rs.exe""#
        );
        assert_eq!(
            quote_windows_arg(r#"C:\dir with "quotes"\"#),
            r#""C:\dir with \"quotes\"\\""#
        );
    }

    #[test]
    fn patch_preserves_unmodified_saved_fields_and_resets_sounds_atomically() {
        let temp_dir = std::env::temp_dir().join(format!("hush-rs-cfg-{}", std::process::id()));
        let cfg_path = temp_dir.join("config.ini");
        let _ = fs::remove_dir_all(&temp_dir);

        let initial = AppConfig {
            hotkey: Hotkey::parse("ctrl+alt+f12").unwrap(),
            mode: HotkeyMode::Toggle,
            sound_enabled: true,
            sound_volume: 100,
            mute_sound: Some(PathBuf::from(r"C:\Sounds\a.wav")),
            unmute_sound: Some(PathBuf::from(r"C:\Sounds\b.wav")),
            scope: MicScope::AllActiveDevices,
            osd_enabled: false,
            check_updates: true,
        };
        save_config(&cfg_path, &initial).unwrap();

        apply_config_patch(&cfg_path, ConfigPatch::SoundVolume(50)).unwrap();
        apply_config_patch(&cfg_path, ConfigPatch::ResetSounds).unwrap();
        let reloaded = load_config(&cfg_path);
        assert_eq!(reloaded.hotkey, initial.hotkey);
        assert_eq!(reloaded.sound_volume, 50);
        assert!(reloaded.mute_sound.is_none());
        assert!(reloaded.unmute_sound.is_none());

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
