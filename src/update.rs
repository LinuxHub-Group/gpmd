//! Lightweight GitHub Releases update checker for `mdview`.
//!
//! Pure-Rust, zero-GPUI, and zero-polling: intended to be invoked once on startup (when
//! `auto_check_updates` is enabled) or explicitly on user request via the background executor.

use std::cmp::Ordering;
use std::io::Read;
use std::time::Duration;

/// GitHub REST API endpoint for the latest published release of `mdview`.
pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/LinuxHub-Group/gpmd/releases/latest";

/// Fallback GitHub Releases page URL when a release payload omits `html_url`.
pub const GITHUB_RELEASES_URL: &str = "https://github.com/LinuxHub-Group/gpmd/releases";

/// Request timeout for release update checks.
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// Hard cap on the GitHub Release JSON payload size (256 KiB).
const MAX_RELEASE_JSON_BYTES: usize = 256 * 1024;

/// Metadata extracted from a GitHub Release response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Release tag name (e.g. `"v0.6.0"`).
    pub tag_name: String,
    /// Browser URL pointing to the release download page.
    pub html_url: String,
}

/// Result of a single update check against GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    /// A newer version is available for download.
    UpdateAvailable(ReleaseInfo),
    /// The running binary is already up to date (or newer than the latest published release).
    UpToDate { latest_tag: String },
    /// Network, HTTP status, or JSON parsing error.
    Failed(String),
}

/// UI-facing update-check lifecycle state shared across the status bar, Settings, and About modal.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Failed(String),
}

/// Parsed semantic version (`MAJOR.MINOR.PATCH[-PRERELEASE]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl SemVer {
    /// Parses a version string such as `"0.5.1-rc.1"`, `"v0.6.0"`, or `"1.2.3+build.4"`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        // Strip optional build metadata (`+...`) per SemVer 2.0.0.
        let without_build = without_v.split('+').next().unwrap_or(without_v);
        let (core, prerelease) = match without_build.split_once('-') {
            Some((c, pre)) if !pre.is_empty() => (c, Some(pre.to_string())),
            Some((c, _)) => (c, None),
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }

        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                // Stable release has higher precedence than a prerelease of the same X.Y.Z.
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ap), Some(bp)) => {
                let ord = match (ap.parse::<u64>(), bp.parse::<u64>()) {
                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                    // SemVer 2.0.0: numeric identifiers have lower precedence than non-numeric.
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => ap.cmp(bp),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Returns `true` if `latest` represents a strictly newer semantic version than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

/// Extracts a top-level JSON string field from a JSON object without pulling in `serde`.
///
/// Tracks brace/bracket nesting depth so nested objects (such as `"author": { "html_url": ... }`
/// or `"assets": [...]`) never shadow top-level fields.
fn extract_top_level_json_string(json: &str, target_key: &str) -> Option<String> {
    let bytes = json.as_bytes();
    let mut i = skip_ws(bytes, 0);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;

    loop {
        i = skip_ws(bytes, i);
        match bytes.get(i) {
            Some(&b'}') | None => return None,
            Some(&b',') => {
                i += 1;
                continue;
            }
            Some(&b'"') => {}
            _ => return None,
        }

        let (key, next_i) = parse_json_string(json, i)?;
        i = skip_ws(bytes, next_i);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(bytes, i + 1);

        if key == target_key && bytes.get(i) == Some(&b'"') {
            let (value, _) = parse_json_string(json, i)?;
            return Some(value);
        }

        i = skip_json_value(json, i)?;
    }
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn parse_json_string(src: &str, start: usize) -> Option<(String, usize)> {
    let bytes = src.as_bytes();
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut i = start + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return Some((out, i + 1));
        }
        if b == b'\\' {
            i += 1;
            let esc = *bytes.get(i)?;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{0008}'),
                b'f' => out.push('\u{000C}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let hex = src.get(i + 1..i + 5)?;
                    let code = u32::from_str_radix(hex, 16).ok()?;
                    if let Some(ch) = char::from_u32(code) {
                        out.push(ch);
                    }
                    i += 4;
                }
                _ => out.push(esc as char),
            }
            i += 1;
        } else {
            let ch = src[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    None
}

fn skip_json_value(src: &str, start: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let i = skip_ws(bytes, start);
    match *bytes.get(i)? {
        b'"' => parse_json_string(src, i).map(|(_, next)| next),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut pos = i;
            while pos < bytes.len() {
                match bytes[pos] {
                    b'"' => {
                        let (_, next) = parse_json_string(src, pos)?;
                        pos = next;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth = depth.saturating_sub(1);
                        pos += 1;
                        if depth == 0 {
                            return Some(pos);
                        }
                        continue;
                    }
                    _ => {}
                }
                pos += 1;
            }
            None
        }
        _ => {
            let mut pos = i;
            while pos < bytes.len()
                && !matches!(bytes[pos], b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t')
            {
                pos += 1;
            }
            Some(pos)
        }
    }
}

/// Parses a GitHub Releases API JSON payload into a [`ReleaseInfo`].
pub fn parse_github_release_json(body: &str) -> Result<ReleaseInfo, String> {
    let tag_name = extract_top_level_json_string(body, "tag_name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Release response missing tag_name".to_string())?;

    let html_url = extract_top_level_json_string(body, "html_url")
        .map(|s| s.trim().to_string())
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
        .unwrap_or_else(|| format!("{GITHUB_RELEASES_URL}/tag/{tag_name}"));

    Ok(ReleaseInfo { tag_name, html_url })
}

/// Performs a blocking update check against [`GITHUB_LATEST_RELEASE_API`].
///
/// Always run this on a background executor; never call it from the UI thread.
pub fn check_for_updates(current_version: &str) -> UpdateCheckOutcome {
    check_for_updates_from_url(current_version, GITHUB_LATEST_RELEASE_API)
}

/// Performs a blocking update check against an arbitrary endpoint (also used in tests).
pub fn check_for_updates_from_url(current_version: &str, api_url: &str) -> UpdateCheckOutcome {
    let ua = format!("mdview/{current_version}");
    let agent = ureq::AgentBuilder::new()
        .timeout(UPDATE_CHECK_TIMEOUT)
        .redirects(5)
        .user_agent(&ua)
        .try_proxy_from_env(true)
        .build();

    let response = match agent
        .get(api_url)
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(resp) => resp,
        Err(ureq::Error::Status(code, _)) => {
            return UpdateCheckOutcome::Failed(format!("HTTP {code}"));
        }
        Err(ureq::Error::Transport(err)) => {
            let reason = err
                .message()
                .filter(|m| !m.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{:?}", err.kind()));
            return UpdateCheckOutcome::Failed(reason);
        }
    };

    let mut body = Vec::new();
    if let Err(err) = response
        .into_reader()
        .take((MAX_RELEASE_JSON_BYTES + 1) as u64)
        .read_to_end(&mut body)
    {
        return UpdateCheckOutcome::Failed(err.to_string());
    }
    if body.len() > MAX_RELEASE_JSON_BYTES {
        return UpdateCheckOutcome::Failed("Release response too large".to_string());
    }

    let text = match String::from_utf8(body) {
        Ok(s) => s,
        Err(_) => return UpdateCheckOutcome::Failed("Invalid UTF-8 in release response".to_string()),
    };

    let info = match parse_github_release_json(&text) {
        Ok(info) => info,
        Err(err) => return UpdateCheckOutcome::Failed(err),
    };

    if is_newer_version(current_version, &info.tag_name) {
        UpdateCheckOutcome::UpdateAvailable(info)
    } else {
        UpdateCheckOutcome::UpToDate {
            latest_tag: info.tag_name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_handles_stable_and_prerelease() {
        assert!(is_newer_version("0.5.0", "v0.5.1"));
        assert!(is_newer_version("0.5.0", "v0.6.0"));
        assert!(is_newer_version("0.5.1-rc.1", "v0.5.1"));
        assert!(is_newer_version("0.5.1-rc.1", "v0.5.1-rc.2"));
        assert!(is_newer_version("0.5.1-rc.2", "v0.5.1-rc.10"));
        assert!(!is_newer_version("0.5.1-rc.1", "v0.5.0"));
        assert!(!is_newer_version("0.5.0", "v0.5.0"));
        assert!(!is_newer_version("0.6.0", "v0.5.9"));
        assert!(!is_newer_version("0.5.0", "not-a-version"));
    }

    #[test]
    fn parse_github_release_ignores_nested_html_urls() {
        let json = r#"{
            "url": "https://api.github.com/repos/LinuxHub-Group/gpmd/releases/123",
            "author": {
                "login": "Xakura",
                "html_url": "https://github.com/Xakura"
            },
            "assets": [
                {
                    "name": "mdview.tar.gz",
                    "browser_download_url": "https://github.com/LinuxHub-Group/gpmd/releases/download/v0.6.0/mdview.tar.gz"
                }
            ],
            "tag_name": "v0.6.0",
            "html_url": "https://github.com/LinuxHub-Group/gpmd/releases/tag/v0.6.0",
            "body": "Notes with \"escaped quotes\" and {braces}"
        }"#;
        let info = parse_github_release_json(json).expect("should parse release json");
        assert_eq!(info.tag_name, "v0.6.0");
        assert_eq!(
            info.html_url,
            "https://github.com/LinuxHub-Group/gpmd/releases/tag/v0.6.0"
        );
    }

    #[test]
    fn parse_github_release_falls_back_when_html_url_missing() {
        let json = r#"{"tag_name": "v0.7.0"}"#;
        let info = parse_github_release_json(json).expect("should parse minimal release json");
        assert_eq!(info.tag_name, "v0.7.0");
        assert_eq!(
            info.html_url,
            "https://github.com/LinuxHub-Group/gpmd/releases/tag/v0.7.0"
        );
    }
}
