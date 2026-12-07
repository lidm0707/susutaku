//! Render an HTML page to a PNG with headless Chromium (for Discord alerts).
//!
//! The page is model-written, so it gets no network at all: every request
//! goes to an unreachable proxy, loopback included (`<-loopback>`), which
//! closes the SSRF door (no metadata/internal fetches from the backend host).
//! A missing browser or any failure just yields `None` — alerts still post.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use headless_chrome::protocol::cdp::Page::{CaptureScreenshotFormatOption, Viewport};
use headless_chrome::{Browser, LaunchOptions};

/// Optional explicit browser binary; otherwise `chromium`/`google-chrome`
/// are looked up on PATH (and `CHROME`).
pub const CHROME_PATH_ENV: &str = "SUSUTAKU_CHROME";
/// Width the page is laid out at; the capture is cut to the page's own
/// height, between these bounds (px).
pub const SHOT_WIDTH: u32 = 1200;
pub const SHOT_MIN_HEIGHT: u32 = 200;
pub const SHOT_MAX_HEIGHT: u32 = 2400;
/// Content height: the body's bottom edge plus its bottom margin (the root
/// element always reports at least the window height).
const PAGE_HEIGHT_JS: &str = "(()=>{const b=document.body;if(!b)return 0;\
const m=parseFloat(getComputedStyle(b).marginBottom)||0;\
return Math.ceil(Math.max(b.scrollHeight,b.getBoundingClientRect().bottom)+m)})()";
/// Browser is killed after this long without CDP traffic.
const IDLE_TIMEOUT_SECS: u64 = 20;
/// Lets fonts/scripts settle after load before the capture.
const SETTLE_MS: u64 = 600;
const NO_NETWORK_PROXY: &str = "--proxy-server=http://127.0.0.1:9";
const PROXY_LOOPBACK_TOO: &str = "--proxy-bypass-list=<-loopback>";

/// PNG of `html`, [`SHOT_WIDTH`] wide and as tall as the page (capped), or
/// `None`. Blocking.
pub fn render_png(html: &str) -> Option<Vec<u8>> {
    let file = temp_page(html)?;
    let shot = capture(&file);
    let _ = std::fs::remove_file(&file);
    match shot {
        Ok(png) => Some(png),
        Err(e) => {
            tracing::warn!("html screenshot failed: {e}");
            None
        }
    }
}

fn temp_page(html: &str) -> Option<PathBuf> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_nanos();
    let path = std::env::temp_dir().join(format!("susutaku-shot-{nanos}.html"));
    std::fs::write(&path, html).ok()?;
    Some(path)
}

fn capture(file: &std::path::Path) -> anyhow_like::Result<Vec<u8>> {
    let options = LaunchOptions {
        headless: true,
        // the backend container has no user namespaces for Chrome's sandbox;
        // the page still has no network (see module docs)
        sandbox: false,
        window_size: Some((SHOT_WIDTH, SHOT_MAX_HEIGHT)),
        path: std::env::var_os(CHROME_PATH_ENV).map(PathBuf::from),
        args: vec![OsStr::new(NO_NETWORK_PROXY), OsStr::new(PROXY_LOOPBACK_TOO)],
        idle_browser_timeout: Duration::from_secs(IDLE_TIMEOUT_SECS),
        ..LaunchOptions::default()
    };
    let browser = Browser::new(options).map_err(anyhow_like::msg)?;
    let tab = browser.new_tab().map_err(anyhow_like::msg)?;
    let url = format!("file://{}", file.display());
    tab.navigate_to(&url).map_err(anyhow_like::msg)?;
    tab.wait_until_navigated().map_err(anyhow_like::msg)?;
    std::thread::sleep(Duration::from_millis(SETTLE_MS));
    let height = tab
        .evaluate(PAGE_HEIGHT_JS, false)
        .ok()
        .and_then(|r| r.value)
        .and_then(|v| v.as_u64())
        .map_or(SHOT_MAX_HEIGHT, |h| {
            u32::try_from(h).unwrap_or(SHOT_MAX_HEIGHT).clamp(SHOT_MIN_HEIGHT, SHOT_MAX_HEIGHT)
        });
    let clip = Viewport {
        x: 0.0,
        y: 0.0,
        width: f64::from(SHOT_WIDTH),
        height: f64::from(height),
        scale: 1.0,
    };
    tab.capture_screenshot(CaptureScreenshotFormatOption::Png, None, Some(clip), true)
        .map_err(anyhow_like::msg)
}

/// Errors from the browser crate flattened to text (no anyhow dependency).
mod anyhow_like {
    pub type Result<T> = std::result::Result<T, String>;
    pub fn msg(e: impl std::fmt::Display) -> String {
        e.to_string()
    }
}
