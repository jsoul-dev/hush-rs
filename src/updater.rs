use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider,
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData,
    BCryptOpenAlgorithmProvider,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::core::{PCWSTR, w};

const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/jsoul-dev/hush-rs/releases/latest";
const ALLOWED_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

const MAX_API_BYTES: usize = 256 * 1024;
const MAX_SUMS_BYTES: usize = 64 * 1024;
const MAX_ASSET_BYTES: usize = 32 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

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
    /// (e.g. `-rc.1`) are rejected so stable users are never offered pre-release builds.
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
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: SemVer,
    pub html_url: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate { current: SemVer },
    Available(ReleaseInfo),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    Setup,
    Portable,
}

/// Detects whether the current executable belongs to an Inno Setup installation (presence of
/// `unins000.exe` beside `hush-rs.exe`) or is running as a standalone portable binary.
#[must_use]
pub fn detect_install_kind(exe_path: &Path) -> InstallKind {
    if let Some(dir) = exe_path.parent()
        && dir.join("unins000.exe").is_file()
    {
        return InstallKind::Setup;
    }
    InstallKind::Portable
}

/// Deletes a leftover `hush-rs.old.exe` created during a previous portable self-update.
pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe()
        && let Some(old_path) = old_binary_path(&exe)
    {
        let _ = fs::remove_file(old_path);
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

fn old_binary_path(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let stem = exe.file_stem()?.to_str()?;
    Some(dir.join(format!("{stem}.old.exe")))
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
/// the verified Setup installer or swaps the portable binary in place and spawns the new version.
pub fn download_and_apply_update(
    release: &ReleaseInfo,
    custom_config_path: Option<&Path>,
) -> Result<(), String> {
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
        InstallKind::Setup => apply_setup_update(&stage_dir, &target_asset.name, &asset_bytes),
        InstallKind::Portable => apply_portable_update(
            &stage_dir,
            &target_asset.name,
            &asset_bytes,
            &current_exe,
            custom_config_path,
        ),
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
) -> Result<(), String> {
    let new_exe_path = if filename.to_ascii_lowercase().ends_with(".zip") {
        let zip_path = stage_dir.join("update.zip");
        write_new_file(&zip_path, bytes)?;

        let tar_exe = system32_tar_path()?;
        let status = Command::new(&tar_exe)
            .arg("-xf")
            .arg(&zip_path)
            .arg("-C")
            .arg(stage_dir)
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

    // Sanity check extracted binary is a regular Windows PE executable (`MZ`).
    let meta =
        fs::metadata(&new_exe_path).map_err(|e| format!("extracted hush-rs.exe missing: {e}"))?;
    if !meta.is_file() || meta.len() < 4096 {
        return Err("extracted hush-rs.exe is invalid or empty".to_string());
    }
    let header = fs::read(&new_exe_path)
        .map_err(|e| format!("could not read extracted hush-rs.exe: {e}"))?;
    if !header.starts_with(b"MZ") {
        return Err("extracted hush-rs.exe is not a valid Windows executable".to_string());
    }

    let old_path = old_binary_path(current_exe)
        .ok_or_else(|| "could not determine backup path for current executable".to_string())?;
    let _ = fs::remove_file(&old_path);

    // Rename running exe aside (supported on NTFS), copy verified new binary into place,
    // and roll back if anything fails.
    fs::rename(current_exe, &old_path)
        .map_err(|e| format!("could not prepare executable for update: {e}"))?;

    if let Err(copy_err) = fs::copy(&new_exe_path, current_exe) {
        let _ = fs::rename(&old_path, current_exe);
        return Err(format!("could not write updated hush-rs.exe: {copy_err}"));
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

fn system32_tar_path() -> Result<PathBuf, String> {
    let sys_root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let tar = sys_root.join("System32").join("tar.exe");
    if !tar.is_file() {
        return Err(format!(
            "Windows built-in '{}' was not found for ZIP extraction",
            tar.display()
        ));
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

// ============================================================================
// Native WinHTTP HTTPS Client (zero external crates; strict host allowlist)
// ============================================================================

struct WinHttpHandle(*mut core::ffi::c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedHttpsUrl {
    host: String,
    path_and_query: String,
}

fn parse_allowed_https_url(raw: &str) -> Result<ParsedHttpsUrl, String> {
    let trimmed = raw.trim();
    if trimmed.chars().any(char::is_control) {
        return Err("URL contains control characters".to_string());
    }
    let rest = trimmed
        .strip_prefix("https://")
        .ok_or_else(|| format!("refusing non-HTTPS URL '{trimmed}'"))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return Err(format!("refusing URL with invalid authority '{authority}'"));
    }
    let host_lower = authority.to_ascii_lowercase();
    if !ALLOWED_HOSTS.contains(&host_lower.as_str()) {
        return Err(format!(
            "refusing download from untrusted host '{host_lower}'"
        ));
    }
    Ok(ParsedHttpsUrl {
        host: host_lower,
        path_and_query: path.to_string(),
    })
}

fn https_get_bytes(initial_url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut current_url = initial_url.to_string();

    for _ in 0..=MAX_REDIRECTS {
        let parsed = parse_allowed_https_url(&current_url)?;
        match winhttp_single_get(&parsed, max_bytes)? {
            HttpResponse::Ok(bytes) => return Ok(bytes),
            HttpResponse::Redirect(next_url) => {
                current_url = next_url;
            }
        }
    }

    Err("too many HTTPS redirects while fetching update".to_string())
}

enum HttpResponse {
    Ok(Vec<u8>),
    Redirect(String),
}

fn winhttp_single_get(url: &ParsedHttpsUrl, max_bytes: usize) -> Result<HttpResponse, String> {
    unsafe {
        let ua: Vec<u16> = format!("hush-rs/{}", env!("CARGO_PKG_VERSION"))
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let session_raw = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session_raw.is_null() {
            return Err("WinHttpOpen failed".to_string());
        }
        let session = WinHttpHandle(session_raw);
        let _ = WinHttpSetTimeouts(session.0, 5_000, 5_000, 10_000, 15_000);

        // Disable automatic redirects so every redirect hop is validated against ALLOWED_HOSTS.
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        let _ = WinHttpSetOption(
            Some(session.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy.to_ne_bytes()),
        );

        let host_w: Vec<u16> = url.host.encode_utf16().chain(std::iter::once(0)).collect();
        let conn_raw = WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), 443, 0);
        if conn_raw.is_null() {
            return Err(format!("could not connect to {}", url.host));
        }
        let conn = WinHttpHandle(conn_raw);

        let path_w: Vec<u16> = url
            .path_and_query
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let req_raw = WinHttpOpenRequest(
            conn.0,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req_raw.is_null() {
            return Err("WinHttpOpenRequest failed".to_string());
        }
        let req = WinHttpHandle(req_raw);

        let headers = w!("Accept: application/vnd.github+json\r\n");
        WinHttpSendRequest(req.0, Some(headers.as_wide()), None, 0, 0, 0)
            .map_err(|e| format!("HTTPS request to {} failed: {e}", url.host))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())
            .map_err(|e| format!("HTTPS response from {} failed: {e}", url.host))?;

        let mut status_code = 0u32;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status_code).cast()),
            &raw mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("failed to read HTTP status code: {e}"))?;

        if matches!(status_code, 301 | 302 | 303 | 307 | 308) {
            let mut loc_len = 0u32;
            let _ = WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_LOCATION,
                PCWSTR::null(),
                None,
                &raw mut loc_len,
                std::ptr::null_mut(),
            );
            if loc_len == 0 || loc_len > 8192 {
                return Err("HTTPS redirect missing Location header".to_string());
            }
            let mut loc_buf = vec![0u16; (loc_len as usize).div_ceil(2)];
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_LOCATION,
                PCWSTR::null(),
                Some(loc_buf.as_mut_ptr().cast()),
                &raw mut loc_len,
                std::ptr::null_mut(),
            )
            .map_err(|e| format!("failed to read redirect Location: {e}"))?;
            let units = (loc_len as usize) / 2;
            let slice = &loc_buf[..units.min(loc_buf.len())];
            let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            return Ok(HttpResponse::Redirect(String::from_utf16_lossy(
                &slice[..end],
            )));
        }

        if status_code != 200 {
            return Err(format!("GitHub returned HTTP {status_code}"));
        }

        let mut out = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(
                req.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &raw mut read,
            )
            .map_err(|e| format!("failed while reading HTTPS response: {e}"))?;
            if read == 0 {
                break;
            }
            if out.len().saturating_add(read as usize) > max_bytes {
                return Err("download exceeded maximum allowed size".to_string());
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }

        Ok(HttpResponse::Ok(out))
    }
}

// ============================================================================
// Windows CNG BCrypt SHA-256 (zero external crates)
// ============================================================================

pub fn sha256_hex(data: &[u8]) -> Result<String, String> {
    struct AlgGuard(BCRYPT_ALG_HANDLE);
    impl Drop for AlgGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = BCryptCloseAlgorithmProvider(self.0, 0);
            }
        }
    }
    struct HashGuard(BCRYPT_HASH_HANDLE);
    impl Drop for HashGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = BCryptDestroyHash(self.0);
            }
        }
    }

    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(
            &raw mut alg,
            BCRYPT_SHA256_ALGORITHM,
            PCWSTR::null(),
            windows::Win32::Security::Cryptography::BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
        .ok()
        .map_err(|e| format!("BCryptOpenAlgorithmProvider failed: {e}"))?;
        let alg = AlgGuard(alg);

        let mut hash = BCRYPT_HASH_HANDLE::default();
        BCryptCreateHash(alg.0, &raw mut hash, None, None, 0)
            .ok()
            .map_err(|e| format!("BCryptCreateHash failed: {e}"))?;
        let hash = HashGuard(hash);

        BCryptHashData(hash.0, data, 0)
            .ok()
            .map_err(|e| format!("BCryptHashData failed: {e}"))?;

        let mut digest = [0u8; 32];
        BCryptFinishHash(hash.0, &mut digest, 0)
            .ok()
            .map_err(|e| format!("BCryptFinishHash failed: {e}"))?;

        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        Ok(hex)
    }
}

/// Looks up the expected 64-char hex SHA-256 digest for `asset_name` in `SHA256SUMS.txt`.
#[must_use]
pub fn find_expected_sha256(sums_text: &str, asset_name: &str) -> Option<String> {
    for raw_line in sums_text
        .strip_prefix('\u{feff}')
        .unwrap_or(sums_text)
        .lines()
    {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && name.eq_ignore_ascii_case(asset_name)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

// ============================================================================
// Minimal GitHub Releases JSON Parser (zero external crates)
// ============================================================================

fn parse_latest_release_json(json: &str) -> Result<ReleaseInfo, String> {
    if extract_top_level_bool(json, "draft") == Some(true)
        || extract_top_level_bool(json, "prerelease") == Some(true)
    {
        return Err("latest release is a draft or pre-release".to_string());
    }

    let tag = extract_top_level_string(json, "tag_name")
        .ok_or_else(|| "GitHub release JSON missing tag_name".to_string())?;
    let version = SemVer::parse(&tag)?;
    let html_url = extract_top_level_string(json, "html_url")
        .filter(|u| u.starts_with("https://github.com/jsoul-dev/hush-rs/releases/"))
        .unwrap_or_else(|| format!("https://github.com/jsoul-dev/hush-rs/releases/tag/{tag}"));

    let assets = extract_release_assets(json);

    Ok(ReleaseInfo {
        tag,
        version,
        html_url,
        assets,
    })
}

fn extract_top_level_string(json: &str, target_key: &str) -> Option<String> {
    let bytes = json.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;

    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth -= 1;
                i += 1;
            }
            b'"' => {
                let (s, next_i) = parse_json_string(json, i)?;
                i = next_i;
                if depth == 1 && s == target_key {
                    i = skip_ws(bytes, i);
                    if i < bytes.len() && bytes[i] == b':' {
                        i = skip_ws(bytes, i + 1);
                        if i < bytes.len() && bytes[i] == b'"' {
                            let (val, _) = parse_json_string(json, i)?;
                            return Some(val);
                        }
                    }
                }
            }
            _ => i += 1,
        }
    }
    None
}

fn extract_top_level_bool(json: &str, target_key: &str) -> Option<bool> {
    let bytes = json.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;

    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth -= 1;
                i += 1;
            }
            b'"' => {
                let (s, next_i) = parse_json_string(json, i)?;
                i = next_i;
                if depth == 1 && s == target_key {
                    i = skip_ws(bytes, i);
                    if i < bytes.len() && bytes[i] == b':' {
                        i = skip_ws(bytes, i + 1);
                        if json[i..].starts_with("true") {
                            return Some(true);
                        }
                        if json[i..].starts_with("false") {
                            return Some(false);
                        }
                    }
                }
            }
            _ => i += 1,
        }
    }
    None
}

fn extract_release_assets(json: &str) -> Vec<ReleaseAsset> {
    let bytes = json.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;

    // Locate top-level `"assets": [ ... ]`
    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth -= 1;
                i += 1;
            }
            b'"' => {
                let Some((s, next_i)) = parse_json_string(json, i) else {
                    break;
                };
                i = next_i;
                if depth == 1 && s == "assets" {
                    i = skip_ws(bytes, i);
                    if i < bytes.len() && bytes[i] == b':' {
                        i = skip_ws(bytes, i + 1);
                        if i < bytes.len() && bytes[i] == b'[' {
                            return parse_assets_array(json, i);
                        }
                    }
                }
            }
            _ => i += 1,
        }
    }
    Vec::new()
}

fn parse_assets_array(json: &str, start_bracket: usize) -> Vec<ReleaseAsset> {
    let bytes = json.as_bytes();
    let mut assets = Vec::new();
    let mut i = start_bracket + 1;
    let mut arr_depth = 1i32;

    while i < bytes.len() && arr_depth > 0 {
        i = skip_ws(bytes, i);
        if i >= bytes.len() {
            break;
        }
        match bytes[i] {
            b']' => {
                arr_depth -= 1;
                i += 1;
            }
            b'{' => {
                // Capture balanced asset object slice
                let obj_start = i;
                let mut obj_depth = 0i32;
                while i < bytes.len() {
                    match bytes[i] {
                        b'"' => {
                            let Some((_, next_i)) = parse_json_string(json, i) else {
                                return assets;
                            };
                            i = next_i;
                        }
                        b'{' => {
                            obj_depth += 1;
                            i += 1;
                        }
                        b'}' => {
                            obj_depth -= 1;
                            i += 1;
                            if obj_depth == 0 {
                                let obj_slice = &json[obj_start..i];
                                if let (Some(name), Some(url)) = (
                                    extract_top_level_string(obj_slice, "name"),
                                    extract_top_level_string(obj_slice, "browser_download_url"),
                                ) && parse_allowed_https_url(&url).is_ok()
                                {
                                    assets.push(ReleaseAsset {
                                        name,
                                        download_url: url,
                                    });
                                }
                                break;
                            }
                        }
                        _ => i += 1,
                    }
                }
            }
            _ => i += 1,
        }
    }
    assets
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn parse_json_string(s: &str, start_quote: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    if bytes.get(start_quote) != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut i = start_quote + 1;
    while i < bytes.len() {
        let ch = s[i..].chars().next()?;
        i += ch.len_utf8();
        match ch {
            '"' => return Some((out, i)),
            '\\' => {
                let esc = s[i..].chars().next()?;
                i += esc.len_utf8();
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'b' => out.push('\u{0008}'),
                    'f' => out.push('\u{000C}'),
                    'u' => {
                        let hex = s.get(i..i + 4)?;
                        let code = u32::from_str_radix(hex, 16).ok()?;
                        i += 4;
                        if let Some(c) = char::from_u32(code) {
                            out.push(c);
                        }
                    }
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
    None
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
    fn enforces_strict_https_github_host_allowlist() {
        assert!(parse_allowed_https_url(LATEST_RELEASE_API_URL).is_ok());
        assert!(
            parse_allowed_https_url(
                "https://release-assets.githubusercontent.com/github-production-release-asset/123"
            )
            .is_ok()
        );
        assert!(parse_allowed_https_url("http://github.com/jsoul-dev/hush-rs").is_err());
        assert!(parse_allowed_https_url("https://evil.com/hush-rs.exe").is_err());
        assert!(parse_allowed_https_url("https://github.com.evil.com/a").is_err());
        assert!(parse_allowed_https_url("https://github.com@evil.com/a").is_err());
        assert!(parse_allowed_https_url("https://github.com:8443/a").is_err());
    }

    #[test]
    fn bcrypt_sha256_matches_nist_test_vector() {
        assert_eq!(
            sha256_hex(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parses_sha256sums_and_github_release_json() {
        let sums = "\u{feff}e98d0835575255b16ed3ce82bd32f97df813e9edf9aa750b9cdd64b01f1fd50a  hush-rs-v0.3.0-windows-x64-portable.zip\n\
            ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  hush-rs-v0.3.0-windows-x64-setup.exe\n";
        assert_eq!(
            find_expected_sha256(sums, "hush-rs-v0.3.0-windows-x64-setup.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(find_expected_sha256(sums, "missing.exe").is_none());

        let sample_json = r#"{
            "tag_name": "v0.3.0",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/jsoul-dev/hush-rs/releases/tag/v0.3.0",
            "author": { "name": "not-an-asset" },
            "assets": [
                {
                    "name": "hush-rs-v0.3.0-windows-x64-setup.exe",
                    "browser_download_url": "https://github.com/jsoul-dev/hush-rs/releases/download/v0.3.0/hush-rs-v0.3.0-windows-x64-setup.exe"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/jsoul-dev/hush-rs/releases/download/v0.3.0/SHA256SUMS.txt"
                },
                {
                    "name": "untrusted.exe",
                    "browser_download_url": "https://evil.example/untrusted.exe"
                }
            ]
        }"#;
        let info = parse_latest_release_json(sample_json).unwrap();
        assert_eq!(info.tag, "v0.3.0");
        assert_eq!(
            info.version,
            SemVer {
                major: 0,
                minor: 3,
                patch: 0
            }
        );
        assert_eq!(info.assets.len(), 2);
        assert_eq!(info.assets[0].name, "hush-rs-v0.3.0-windows-x64-setup.exe");
        assert_eq!(info.assets[1].name, "SHA256SUMS.txt");
    }
}
