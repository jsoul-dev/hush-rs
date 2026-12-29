mod http;
mod verify;

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

use self::http::https_get_bytes;
use self::verify::{find_expected_sha256, parse_latest_release_json, sha256_hex};

const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/jsoul-dev/hush-rs/releases/latest";

const MAX_API_BYTES: usize = 256 * 1024;
const MAX_SUMS_BYTES: usize = 64 * 1024;
const MAX_ASSET_BYTES: usize = 32 * 1024 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static UPDATE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl SemVer {
    #[must_use]
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self {
            major: 0,
            minor: 0,
            patch: 0,
        })
    }

    /// Parses strict `MAJOR.MINOR.PATCH` (with optional leading `v`). Pre-release suffixes
    /// are rejected so stable users are never offered pre-release builds.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        let clean = trimmed.strip_prefix('v').unwrap_or(trimmed);
        let mut parts = clean.split('.');
        let major = parts
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            .ok_or_else(|| format!("invalid version '{raw}'"))?;
        let minor = parts
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            .ok_or_else(|| format!("invalid version '{raw}'"))?;
        let patch = parts
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            .ok_or_else(|| format!("invalid version '{raw}'"))?;
        if parts.next().is_some() {
            return Err(format!("invalid version '{raw}'"));
        }
        Ok(Self {
            major,
            minor,
            patch,
        })
    }
}

impl std::fmt::Display for SemVer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: SemVer,
    pub(crate) assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate { current: SemVer },
    Available(ReleaseInfo),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// Portable binary was swapped and the new process spawned; exit immediately so the new
    /// instance can acquire `InstanceLock`.
    ExitForPortableSwap,
    /// Verified Inno Setup wizard was launched; stay alive until the user proceeds and Inno
    /// Setup's `CloseApplications` gracefully closes `hush-rs.exe`.
    SetupWizardLaunched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstallKind {
    Setup,
    Portable,
}

fn detect_install_kind(exe_path: &Path) -> InstallKind {
    if let Some(dir) = exe_path.parent()
        && dir.join("unins000.exe").is_file()
    {
        return InstallKind::Setup;
    }
    InstallKind::Portable
}

/// Deletes leftover `hush-rs.old.exe` / `hush-rs.new.exe` files from a prior portable update.
pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(old_path) = sibling_binary_path(&exe, "old") {
            let _ = fs::remove_file(old_path);
        }
        if let Some(new_path) = sibling_binary_path(&exe, "new") {
            let _ = fs::remove_file(new_path);
        }
    }
}

/// Waits briefly for the previous process PID to exit after a portable self-update so it
/// releases `InstanceLock` cleanly before this new instance acquires it.
pub fn wait_for_previous_instance(pid: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(handle, 5000);
            let _ = CloseHandle(handle);
        }
    }
}

fn sibling_binary_path(exe: &Path, suffix: &str) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let stem = exe.file_stem()?.to_str()?;
    Some(dir.join(format!("{stem}.{suffix}.exe")))
}

/// Queries GitHub Releases API over `WinHTTP` (strict HTTPS + host allowlist) and compares the
/// latest stable release against the running binary's version.
pub fn check_for_updates() -> Result<UpdateCheckOutcome, String> {
    let body = https_get_bytes(LATEST_RELEASE_API_URL, MAX_API_BYTES)?;
    let text = String::from_utf8(body)
        .map_err(|_| "GitHub release response was not valid UTF-8".to_string())?;
    let release = parse_latest_release_json(&text)?;
    let current = SemVer::current();
    if release.version > current {
        Ok(UpdateCheckOutcome::Available(release))
    } else {
        Ok(UpdateCheckOutcome::UpToDate { current })
    }
}

/// Downloads `SHA256SUMS.txt` + the appropriate release artifact (Setup installer or Portable
/// ZIP) over HTTPS, verifies the SHA-256 hash using Windows CNG (`BCrypt`), and either launches
/// the verified Setup wizard or stages and atomically swaps the portable binary in place.
pub fn download_and_apply_update(
    release: &ReleaseInfo,
    custom_config_path: Option<&Path>,
    shutting_down: &AtomicBool,
) -> Result<ApplyOutcome, String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("failed to resolve current exe: {e}"))?;
    let install_kind = detect_install_kind(&current_exe);

    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .ok_or_else(|| {
            "release is missing SHA256SUMS.txt; refusing unverified update".to_string()
        })?;

    let target_asset = select_target_asset(release, install_kind)?;

    let sums_bytes = https_get_bytes(&sums_asset.download_url, MAX_SUMS_BYTES)?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|_| "SHA256SUMS.txt was not valid UTF-8".to_string())?;
    let expected_hash = find_expected_sha256(&sums_text, &target_asset.name).ok_or_else(|| {
        format!(
            "SHA256SUMS.txt does not contain a checksum for '{}'; refusing unverified update",
            target_asset.name
        )
    })?;

    let asset_bytes = https_get_bytes(&target_asset.download_url, MAX_ASSET_BYTES)?;
    let actual_hash = sha256_hex(&asset_bytes)?;
    if !actual_hash.eq_ignore_ascii_case(&expected_hash) {
        return Err(format!(
            "SHA-256 verification failed for '{}'.\nExpected: {expected_hash}\nActual:   {actual_hash}",
            target_asset.name
        ));
    }

    let stage_dir = create_unique_staging_dir()?;
    let result = match install_kind {
        InstallKind::Setup => apply_setup_update(&stage_dir, &target_asset.name, &asset_bytes)
            .map(|()| ApplyOutcome::SetupWizardLaunched),
        InstallKind::Portable => apply_portable_update(
            &stage_dir,
            &target_asset.name,
            &asset_bytes,
            &current_exe,
            custom_config_path,
            shutting_down,
        )
        .map(|()| ApplyOutcome::ExitForPortableSwap),
    };

    if result.is_err() || install_kind == InstallKind::Portable {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    result
}

fn select_target_asset(
    release: &ReleaseInfo,
    install_kind: InstallKind,
) -> Result<&ReleaseAsset, String> {
    let expected_setup = format!("hush-rs-{}-windows-x64-setup.exe", release.tag);
    let expected_portable = format!("hush-rs-{}-windows-x64-portable.zip", release.tag);

    match install_kind {
        InstallKind::Setup => release
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&expected_setup))
            .or_else(|| {
                release
                    .assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with("-setup.exe"))
            })
            .ok_or_else(|| {
                format!(
                    "release {} does not include a Windows Setup installer",
                    release.tag
                )
            }),
        InstallKind::Portable => release
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&expected_portable))
            .or_else(|| {
                release
                    .assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with("-portable.zip"))
            })
            .or_else(|| {
                release
                    .assets
                    .iter()
                    .find(|a| a.name.eq_ignore_ascii_case("hush-rs.exe"))
            })
            .ok_or_else(|| {
                format!(
                    "release {} does not include a portable Windows binary",
                    release.tag
                )
            }),
    }
}

fn apply_setup_update(stage_dir: &Path, filename: &str, bytes: &[u8]) -> Result<(), String> {
    let safe_name = Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("invalid installer filename '{filename}'"))?;
    let installer_path = stage_dir.join(safe_name);
    write_new_file(&installer_path, bytes)?;

    Command::new(&installer_path)
        .args(["/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
        .spawn()
        .map_err(|e| format!("failed to launch verified installer: {e}"))?;
    Ok(())
}

fn apply_portable_update(
    stage_dir: &Path,
    filename: &str,
    bytes: &[u8],
    current_exe: &Path,
    custom_config_path: Option<&Path>,
    shutting_down: &AtomicBool,
) -> Result<(), String> {
    let extracted_exe = if filename.to_ascii_lowercase().ends_with(".zip") {
        let zip_path = stage_dir.join("update.zip");
        write_new_file(&zip_path, bytes)?;

        let tar_exe = system32_tar_path()?;
        let status = Command::new(&tar_exe)
            .creation_flags(CREATE_NO_WINDOW)
            .arg("-xf")
            .arg(&zip_path)
            .arg("-C")
            .arg(stage_dir)
            .arg("--")
            .arg("hush-rs.exe")
            .status()
            .map_err(|e| format!("failed to run System32 tar.exe to extract update: {e}"))?;
        if !status.success() {
            return Err("failed to extract hush-rs.exe from verified portable archive".to_string());
        }
        stage_dir.join("hush-rs.exe")
    } else {
        let path = stage_dir.join("hush-rs.exe");
        write_new_file(&path, bytes)?;
        path
    };

    validate_extracted_pe(&extracted_exe)?;

    let old_path = sibling_binary_path(current_exe, "old")
        .ok_or_else(|| "could not determine backup path for current executable".to_string())?;
    let new_sibling = sibling_binary_path(current_exe, "new")
        .ok_or_else(|| "could not determine staging path beside current executable".to_string())?;

    let _ = fs::remove_file(&old_path);
    let _ = fs::remove_file(&new_sibling);

    // Stage the full copy onto the target directory's volume FIRST so disk-full / permission
    // errors fail cleanly without ever touching the running `current_exe`.
    fs::copy(&extracted_exe, &new_sibling)
        .map_err(|e| format!("could not stage updated hush-rs.exe beside current binary: {e}"))?;

    if shutting_down.load(Ordering::Acquire) {
        let _ = fs::remove_file(&new_sibling);
        return Err("update aborted because hush-rs is shutting down".to_string());
    }

    // Two instant same-volume NTFS renames; roll back cleanly on any failure.
    if let Err(err) = fs::rename(current_exe, &old_path) {
        let _ = fs::remove_file(&new_sibling);
        return Err(format!("could not prepare executable for update: {err}"));
    }

    if let Err(err) = fs::rename(&new_sibling, current_exe) {
        let _ = fs::rename(&old_path, current_exe);
        let _ = fs::remove_file(&new_sibling);
        return Err(format!("could not place updated hush-rs.exe: {err}"));
    }

    let mut cmd = Command::new(current_exe);
    cmd.arg("--wait-update").arg(std::process::id().to_string());
    if let Some(cfg) = custom_config_path {
        cmd.arg("--config").arg(cfg);
    }
    if let Err(spawn_err) = cmd.spawn() {
        let _ = fs::remove_file(current_exe);
        let _ = fs::rename(&old_path, current_exe);
        return Err(format!("updated binary failed to launch: {spawn_err}"));
    }

    Ok(())
}

/// Validates extracted `hush-rs.exe` without following symlinks and without loading the entire
/// binary into memory (reads only the 2-byte `MZ` PE header).
fn validate_extracted_pe(path: &Path) -> Result<(), String> {
    let meta =
        fs::symlink_metadata(path).map_err(|e| format!("extracted hush-rs.exe missing: {e}"))?;
    if !meta.file_type().is_file() {
        return Err("extracted hush-rs.exe is not a regular file".to_string());
    }
    if !(4096..=MAX_ASSET_BYTES as u64).contains(&meta.len()) {
        return Err("extracted hush-rs.exe size is outside valid bounds".to_string());
    }
    let mut file =
        File::open(path).map_err(|e| format!("could not open extracted hush-rs.exe: {e}"))?;
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic)
        .map_err(|e| format!("could not read extracted hush-rs.exe header: {e}"))?;
    if &magic != b"MZ" {
        return Err("extracted hush-rs.exe is not a valid Windows executable".to_string());
    }
    Ok(())
}

/// Resolves `System32\tar.exe` using Win32 `GetSystemDirectoryW` (never trusting the mutable
/// `SystemRoot` environment variable).
fn system32_tar_path() -> Result<PathBuf, String> {
    let mut buf = [0u16; 512];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("failed to resolve Windows System32 directory".to_string());
    }
    let sys_dir = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
    let tar = sys_dir.join("tar.exe");
    let meta = fs::symlink_metadata(&tar)
        .map_err(|_| format!("Windows built-in '{}' was not found", tar.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!("'{}' is not a regular file", tar.display()));
    }
    Ok(tar)
}

fn create_unique_staging_dir() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..16 {
        let seq = UPDATE_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = base.join(format!("hush-rs-update-{pid}-{seq}"));
        if fs::create_dir(&candidate).is_ok() {
            return Ok(candidate);
        }
    }
    Err("failed to create temporary update directory".to_string())
}

fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("failed to create '{}': {e}", path.display()))?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_compares_semver() {
        assert!(SemVer::parse("v0.3.0").unwrap() > SemVer::parse("0.2.1").unwrap());
        assert_eq!(
            SemVer::parse("v1.2.3").unwrap(),
            SemVer::parse("1.2.3").unwrap()
        );
        assert!(SemVer::parse("v0.3.0-rc1").is_err());
        assert!(SemVer::parse("not-a-version").is_err());
    }

    #[test]
    fn resolves_system32_tar_without_env_trust() {
        let tar = system32_tar_path().unwrap();
        assert!(tar.is_absolute());
        assert!(tar.ends_with("tar.exe"));
    }
}
