use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
};
use windows::core::PCWSTR;

use super::http::parse_allowed_https_url;
use super::{ReleaseAsset, ReleaseInfo, SemVer};

/// Computes lowercase SHA-256 hex using Windows CNG (`BCrypt`) with zero external crates.
pub(super) fn sha256_hex(data: &[u8]) -> Result<String, String> {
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
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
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
/// Malformed lines are skipped safely rather than aborting the scan.
#[must_use]
pub(super) fn find_expected_sha256(sums_text: &str, asset_name: &str) -> Option<String> {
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
        let (Some(hash), Some(raw_name), None) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let name = raw_name.trim_start_matches('*');
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && name.eq_ignore_ascii_case(asset_name)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub(super) fn parse_latest_release_json(json: &str) -> Result<ReleaseInfo, String> {
    if extract_top_level_bool(json, "draft") == Some(true)
        || extract_top_level_bool(json, "prerelease") == Some(true)
    {
        return Err("latest release is a draft or pre-release".to_string());
    }

    let tag = extract_top_level_string(json, "tag_name")
        .ok_or_else(|| "GitHub release JSON missing tag_name".to_string())?;
    let version = SemVer::parse(&tag)?;
    let assets = extract_release_assets(json);

    Ok(ReleaseInfo {
        tag,
        version,
        assets,
    })
}

/// Finds the byte offset of the JSON value following `"<target_key>":` at top-level object depth 1.
fn find_top_level_value_start(json: &str, target_key: &str) -> Option<usize> {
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
                let (key, next_i) = parse_json_string(json, i)?;
                i = next_i;
                if depth == 1 && key == target_key {
                    i = skip_ws(bytes, i);
                    if i < bytes.len() && bytes[i] == b':' {
                        return Some(skip_ws(bytes, i + 1));
                    }
                }
            }
            _ => i += 1,
        }
    }
    None
}

fn extract_top_level_string(json: &str, target_key: &str) -> Option<String> {
    let start = find_top_level_value_start(json, target_key)?;
    if json.as_bytes().get(start) == Some(&b'"') {
        parse_json_string(json, start).map(|(val, _)| val)
    } else {
        None
    }
}

fn extract_top_level_bool(json: &str, target_key: &str) -> Option<bool> {
    let start = find_top_level_value_start(json, target_key)?;
    if json[start..].starts_with("true") {
        Some(true)
    } else if json[start..].starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn extract_release_assets(json: &str) -> Vec<ReleaseAsset> {
    let Some(start) = find_top_level_value_start(json, "assets") else {
        return Vec::new();
    };
    if json.as_bytes().get(start) != Some(&b'[') {
        return Vec::new();
    }
    parse_assets_array(json, start)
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
    fn bcrypt_sha256_matches_nist_test_vector() {
        assert_eq!(
            sha256_hex(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parses_sha256sums_skipping_malformed_lines_and_parses_release_json() {
        let sums = "\u{feff}malformed_single_token_line\n\
            too many tokens on this line\n\
            e98d0835575255b16ed3ce82bd32f97df813e9edf9aa750b9cdd64b01f1fd50a  hush-rs-v0.3.0-windows-x64-portable.zip\n\
            ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  *hush-rs-v0.3.0-windows-x64-setup.exe\n";
        assert_eq!(
            find_expected_sha256(sums, "hush-rs-v0.3.0-windows-x64-setup.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(find_expected_sha256(sums, "missing.exe").is_none());

        let sample_json = r#"{
            "tag_name": "v0.3.0",
            "draft": false,
            "prerelease": false,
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
