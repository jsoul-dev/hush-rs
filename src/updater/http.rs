use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::{PCWSTR, w};

const ALLOWED_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const MAX_REDIRECTS: usize = 5;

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
pub(super) struct ParsedHttpsUrl {
    pub host: String,
    pub path_and_query: String,
}

/// Validates an HTTPS URL strictly against `ALLOWED_HOSTS`, rejecting control/whitespace bytes,
/// userinfo (`@`), explicit ports, backslashes, and non-HTTPS schemes, and stripping `#fragment`.
pub(super) fn parse_allowed_https_url(raw: &str) -> Result<ParsedHttpsUrl, String> {
    let trimmed = raw.trim();
    if trimmed.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return Err("URL contains invalid control or whitespace characters".to_string());
    }
    let has_https = trimmed
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"));
    if !has_https {
        return Err(format!("refusing non-HTTPS URL '{trimmed}'"));
    }
    let rest = &trimmed[8..];
    // Strip any URL fragment before parsing authority and path/query.
    let without_frag = rest.split_once('#').map_or(rest, |(before, _)| before);

    let (authority, path_and_query) = match without_frag.find(['/', '?']) {
        Some(idx) if without_frag.as_bytes()[idx] == b'/' => {
            (&without_frag[..idx], without_frag[idx..].to_string())
        }
        Some(idx) => (&without_frag[..idx], format!("/{}", &without_frag[idx..])),
        None => (without_frag, "/".to_string()),
    };

    if authority.is_empty()
        || authority.contains('@')
        || authority.contains(':')
        || authority.contains('\\')
    {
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
        path_and_query,
    })
}

fn resolve_redirect_url(current_host: &str, location: &str) -> String {
    let trimmed = location.trim();
    if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        format!("https://{current_host}{trimmed}")
    } else {
        trimmed.to_string()
    }
}

pub(super) fn https_get_bytes(initial_url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut current_url = initial_url.to_string();

    for _ in 0..=MAX_REDIRECTS {
        let parsed = parse_allowed_https_url(&current_url)?;
        match winhttp_single_get(&parsed, max_bytes)? {
            HttpResponse::Ok(bytes) => return Ok(bytes),
            HttpResponse::Redirect(location) => {
                current_url = resolve_redirect_url(&parsed.host, &location);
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

        WinHttpSetTimeouts(session.0, 5_000, 5_000, 10_000, 15_000)
            .map_err(|e| format!("failed to configure WinHTTP timeouts: {e}"))?;

        // Fail closed if redirect policy cannot be locked to NEVER so WinHTTP can never
        // automatically follow a redirect to an untrusted host.
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        WinHttpSetOption(
            Some(session.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy.to_ne_bytes()),
        )
        .map_err(|e| format!("failed to lock WinHTTP redirect policy: {e}"))?;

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

        let api_headers = w!("Accept: application/vnd.github+json\r\n");
        let headers_slice = (url.host == "api.github.com").then(|| api_headers.as_wide());
        WinHttpSendRequest(req.0, headers_slice, None, 0, 0, 0)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_strict_https_github_host_allowlist_and_sanitization() {
        let ok = parse_allowed_https_url(
            "HTTPS://api.github.com/repos/jsoul-dev/hush-rs/releases/latest#frag",
        )
        .unwrap();
        assert_eq!(ok.host, "api.github.com");
        assert_eq!(
            ok.path_and_query,
            "/repos/jsoul-dev/hush-rs/releases/latest"
        );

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
        assert!(parse_allowed_https_url("https://github.com/a b").is_err());
        assert!(parse_allowed_https_url("https://github.com\\evil.com/a").is_err());

        // Path-relative redirect resolves safely against current host, protocol-relative rejected.
        let rel = resolve_redirect_url("github.com", "/jsoul-dev/hush-rs/releases/latest");
        assert!(parse_allowed_https_url(&rel).is_ok());
        let proto_rel = resolve_redirect_url("github.com", "//evil.com/a");
        assert!(parse_allowed_https_url(&proto_rel).is_err());
    }
}
