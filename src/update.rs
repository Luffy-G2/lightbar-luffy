//! Update check: asks GitHub for the newest "luffy" tag of this fork.
//!
//! Source-only releases: the bar menu only shows a link to the release page,
//! never a download. The check runs in a background thread, at start and then
//! at most once a day; it never blocks the bar.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::*;

use crate::util::{log, w16};

/// Tag of this build. Bump this line with each fork release.
pub const FORK_TAG: &str = "v0.2.19-luffy.6";

/// URL prefix for release links (checked before opening a link).
const API_HOST: &str = "api.github.com";
const API_PATH: &str = "/repos/Luffy-G2/lightbar-luffy/releases?per_page=30";
const RELEASES_PREFIX: &str = "https://github.com/Luffy-G2/lightbar-luffy/releases/";
/// Between two automatic checks on start.
const THROTTLE: Duration = Duration::from_secs(24 * 60 * 60);
/// Largest response body we read (bytes); the list is a few KB.
const BODY_LIMIT: usize = 1 << 20;

/// Result of the newest check.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// No check has run yet.
    Unknown,
    /// A check is running right now.
    Checking,
    /// This build is the newest luffy tag (contains the tag we checked against).
    Current(String),
    /// A newer luffy tag exists; `url` is its release page.
    Newer { tag: String, url: String },
    /// The check failed (offline, HTTP error, bad response). Details in the log.
    Failed,
}

static STATE: Mutex<State> = Mutex::new(State::Unknown);
/// True while a background check runs (no two checks at once).
static RUNNING: AtomicBool = AtomicBool::new(false);
/// When the last check finished (for the 24 h throttle).
static LAST_DONE: Mutex<Option<Instant>> = Mutex::new(None);

/// Cached state for the menu.
pub fn state() -> State {
    STATE.lock().map(|s| s.clone()).unwrap_or(State::Unknown)
}

/// Automatic check at start: does nothing if a check runs or if the last one
/// finished less than 24 hours ago.
pub fn kick() {
    let fresh = LAST_DONE.lock().ok().and_then(|l| *l).is_some_and(|t| t.elapsed() < THROTTLE);
    if fresh {
        return;
    }
    refresh();
}

/// Start a background check now (ignores the 24 h limit, still no two at once).
/// Returns at once.
pub fn refresh() {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Ok(mut s) = STATE.lock() {
        *s = State::Checking;
    }
    let spawned = std::thread::Builder::new().name("update-check".into()).spawn(|| {
        let result = check_remote();
        if let Ok(mut s) = STATE.lock() {
            *s = result;
        }
        if let Ok(mut l) = LAST_DONE.lock() {
            *l = Some(Instant::now());
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::SeqCst);
        if let Ok(mut s) = STATE.lock() {
            *s = State::Failed;
        }
        log("Update-Prüfung: Thread konnte nicht gestartet werden");
    }
}

/// Release page link for a tag, after checking the tag has only safe characters.
pub fn release_url(tag: &str) -> String {
    if safe_tag_chars(tag) {
        format!("{RELEASES_PREFIX}tag/{tag}")
    } else {
        format!("{RELEASES_PREFIX}")
    }
}

/// One network check (blocking; only call from the background thread).
fn check_remote() -> State {
    let headers = [
        ("Accept", "application/vnd.github+json"),
        ("User-Agent", "lightbar-luffy-update-check"),
        ("X-GitHub-Api-Version", "2022-11-28"),
    ];
    let (status, body) = match https_get(API_HOST, API_PATH, &headers) {
        Ok(v) => v,
        Err(e) => {
            log(&format!("Update-Prüfung fehlgeschlagen: {e}"));
            return State::Failed;
        }
    };
    if status != 200 {
        log(&format!("Update-Prüfung: GitHub antwortet mit HTTP {status}"));
        return State::Failed;
    }
    let json: serde_json::Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => {
            log(&format!("Update-Prüfung: Antwort nicht lesbar ({e})"));
            return State::Failed;
        }
    };
    let Some((tag, url)) = newest_from_json(&json) else {
        log("Update-Prüfung: kein luffy-Tag in den Releases gefunden");
        return State::Failed;
    };
    let state = match (parse_tag(&tag), parse_tag(FORK_TAG)) {
        (Some(remote), Some(local)) if remote.ver > local.ver => State::Newer { tag, url },
        (Some(_), Some(_)) => State::Current(FORK_TAG.to_string()),
        _ => {
            log(&format!("Update-Prüfung: Tag nicht lesbar ({tag})"));
            State::Failed
        }
    };
    match &state {
        State::Current(t) => log(&format!("Update-Prüfung: aktuell ({t})")),
        State::Newer { tag, .. } => log(&format!("Update-Prüfung: neuer Tag {tag}")),
        _ => {}
    }
    state
}

// ------------------------------------------------------------- Tag parsing

/// Fork tag `vMAJOR.MINOR.PATCH-luffy.N`, compared as numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Tag {
    ver: (u64, u64, u64, u64),
}

/// Read a fork tag. Old tags (`-omar.`, `-luufy.`) and other names return None.
fn parse_tag(s: &str) -> Option<Tag> {
    let rest = s.strip_prefix('v')?;
    let (base, n) = rest.split_once("-luffy.")?;
    let digits = |p: &str| -> Option<u64> {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse().ok()
    };
    let parts: Vec<&str> = base.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    Some(Tag { ver: (digits(parts[0])?, digits(parts[1])?, digits(parts[2])?, digits(n)?) })
}

/// Only ASCII letters, digits and `._-` may appear in a tag that goes into a URL.
fn safe_tag_chars(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Only release-page links of this repo are opened.
fn valid_release_url(u: &str) -> bool {
    let Some(rest) = u.strip_prefix(RELEASES_PREFIX) else { return false };
    !rest.is_empty()
        && u.len() <= 200
        && !rest.contains("..")
        && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_'))
}

/// Pick the newest luffy tag from the GitHub releases JSON array.
/// Returns (tag, release page URL). Drafts and other tags are ignored.
fn newest_from_json(json: &serde_json::Value) -> Option<(String, String)> {
    let list = json.as_array()?;
    let mut best: Option<(Tag, String, Option<String>)> = None;
    for item in list {
        if item["draft"].as_bool().unwrap_or(false) {
            continue;
        }
        let Some(tag) = item["tag_name"].as_str() else { continue };
        let Some(parsed) = parse_tag(tag) else { continue };
        if !safe_tag_chars(tag) {
            continue;
        }
        let html = item["html_url"].as_str().map(str::to_string);
        if best.as_ref().is_none_or(|(b, _, _)| parsed.ver > b.ver) {
            best = Some((parsed, tag.to_string(), html));
        }
    }
    let (_, tag, html) = best?;
    let url = html.filter(|h| valid_release_url(h)).unwrap_or_else(|| release_url(&tag));
    Some((tag, url))
}

// ---------------------------------------------------------------- WinHTTP

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// HTTPS GET with WinHTTP (Windows certificates and Windows proxy settings).
/// Returns (HTTP status, body).
fn https_get(host: &str, path: &str, headers: &[(&str, &str)]) -> Result<(u32, String), String> {
    unsafe {
        let agent = w16("lightbar-luffy-update-check");
        let session = Handle(WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        ));
        if session.0.is_null() {
            return Err(format!("WinHTTP nicht verfügbar ({})", GetLastError()));
        }
        WinHttpSetTimeouts(session.0, 5000, 5000, 8000, 8000);
        let conn = Handle(WinHttpConnect(session.0, w16(host).as_ptr(), INTERNET_DEFAULT_HTTPS_PORT as u16, 0));
        if conn.0.is_null() {
            return Err(format!("keine Verbindung zu {host} ({})", GetLastError()));
        }
        let req = Handle(WinHttpOpenRequest(
            conn.0,
            w16("GET").as_ptr(),
            w16(path).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if req.0.is_null() {
            return Err(format!("Anfrage nicht möglich ({})", GetLastError()));
        }
        let header_text: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
        let h = w16(&header_text);
        if WinHttpSendRequest(req.0, h.as_ptr(), (h.len() - 1) as u32, std::ptr::null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(req.0, std::ptr::null_mut()) == 0
        {
            return Err(format!("{host} nicht erreichbar ({})", GetLastError()));
        }
        let mut status: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut _ as _,
            &mut size,
            std::ptr::null_mut(),
        );
        let mut body = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req.0, &mut avail) == 0 || avail == 0 {
                break;
            }
            let chunk = avail.min(64 * 1024) as usize;
            let mut buf = vec![0u8; chunk];
            let mut read = 0u32;
            if WinHttpReadData(req.0, buf.as_mut_ptr() as _, chunk as u32, &mut read) == 0 || read == 0 {
                break;
            }
            body.extend_from_slice(&buf[..read as usize]);
            if body.len() > BODY_LIMIT {
                break;
            }
        }
        Ok((status, String::from_utf8_lossy(&body).into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn releases() -> serde_json::Value {
        serde_json::json!([
            { "tag_name": "v0.2.19-omar.1", "html_url": "https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-omar.1", "draft": false },
            { "tag_name": "v0.2.19-luufy.3", "html_url": "https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-luufy.3", "draft": false },
            { "tag_name": "v0.2.19-luffy.4", "html_url": "https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-luffy.4", "draft": false },
            { "tag_name": "v0.2.19-luffy.9", "html_url": "https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-luffy.9", "draft": false },
            { "tag_name": "v0.2.19-luffy.10", "html_url": "https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-luffy.10", "draft": false },
            { "tag_name": "v0.2.19-luffy.11", "html_url": "https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-luffy.11", "draft": true },
            { "tag_name": "v9.9.9-luffy.99", "html_url": "https://evil.example/x", "draft": true },
            { "tag_name": "nightly", "draft": false }
        ])
    }

    #[test]
    fn parses_only_fork_tags() {
        assert_eq!(parse_tag("v0.2.19-luffy.10"), Some(Tag { ver: (0, 2, 19, 10) }));
        assert_eq!(parse_tag("v0.2.19-omar.10"), None);
        assert_eq!(parse_tag("v0.2.19-luufy.3"), None);
        assert_eq!(parse_tag("v0.2.19-luffy."), None);
        assert_eq!(parse_tag("v0.2-luffy.1"), None);
        assert_eq!(parse_tag("0.2.19-luffy.1"), None);
    }

    #[test]
    fn newest_ignores_drafts_and_old_names() {
        let (tag, url) = newest_from_json(&releases()).unwrap();
        assert_eq!(tag, "v0.2.19-luffy.10");
        assert_eq!(url, "https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-luffy.10");
    }

    #[test]
    fn no_valid_tags_gives_none() {
        let empty = serde_json::json!([]);
        assert!(newest_from_json(&empty).is_none());
        let old = serde_json::json!([{ "tag_name": "v0.2.19-omar.2", "draft": false }]);
        assert!(newest_from_json(&old).is_none());
    }

    #[test]
    fn newer_older_equal() {
        let local = parse_tag(FORK_TAG).unwrap();
        let newer = parse_tag("v0.2.19-luffy.10").unwrap();
        let older = parse_tag("v0.2.19-luffy.3").unwrap();
        assert!(newer.ver > local.ver);
        assert!(!(older.ver > local.ver));
        assert!(!(local.ver > local.ver));
    }

    #[test]
    fn urls_are_checked() {
        assert!(valid_release_url("https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-luffy.4"));
        assert!(!valid_release_url("https://evil.example/releases/tag/v1"));
        assert!(!valid_release_url("https://github.com/Luffy-G2/lightbar-luffy/releases/../../../x"));
        assert_eq!(release_url("v0.2.19-luffy.4"), "https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-luffy.4");
        assert!(!release_url("bad tag/../").contains("bad tag"));
    }

    #[test]
    fn bad_html_url_falls_back_to_tag_page() {
        let json = serde_json::json!([
            { "tag_name": "v0.2.19-luffy.5", "html_url": "https://evil.example/thing", "draft": false }
        ]);
        let (tag, url) = newest_from_json(&json).unwrap();
        assert_eq!(tag, "v0.2.19-luffy.5");
        assert_eq!(url, "https://github.com/Luffy-G2/lightbar-luffy/releases/tag/v0.2.19-luffy.5");
    }

    #[test]
    fn url_prefix_is_this_repo() {
        assert_eq!(RELEASES_PREFIX, "https://github.com/Luffy-G2/lightbar-luffy/releases/");
    }
}
