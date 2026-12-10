//! Self-update from GitHub Releases.
//!
//! Every release built by CI carries `kiseki.exe` and `kiseki.exe.sha256`.
//! We look at the latest release, and if it's newer than us, download the
//! exe, check the hash and swap it in place of the running one. Windows lets
//! you rename a running executable (but not overwrite it), so the old binary
//! is moved aside to `kiseki.old.exe` and cleaned up on the next start.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use sha2::{Digest, Sha256};

const LATEST_URL: &str = "https://api.github.com/repos/senzukisu/Kiseki/releases/latest";
const ASSET: &str = "kiseki.exe";
const USER_AGENT: &str = concat!("Kiseki/", env!("CARGO_PKG_VERSION"));
const MAX_EXE_SIZE: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

impl Release {
    pub fn version(&self) -> &str {
        self.tag_name.trim_start_matches('v')
    }

    /// Size of the exe we'd download, in bytes.
    pub fn download_size(&self) -> Option<u64> {
        self.assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(ASSET))
            .map(|a| a.size)
            .filter(|s| *s > 0)
    }

    fn asset(&self, name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
            .map(|a| a.browser_download_url.as_str())
    }
}

#[derive(Debug, Clone, Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    /// Bytes received so far and the expected total (0 if unknown).
    Downloading {
        done: u64,
        total: u64,
    },
    Failed(String),
}

/// Shared between the UI and the background worker.
#[derive(Clone, Default)]
pub struct Updater {
    state: Arc<Mutex<State>>,
}

impl Updater {
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    fn set(&self, s: State) {
        *self.state.lock().unwrap() = s;
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.state(), State::Checking | State::Downloading { .. })
    }

    /// Looks for a new release in the background. `repaint` is called when
    /// the state changes so the UI can react.
    pub fn check(&self, repaint: impl Fn() + Send + 'static) {
        if self.is_busy() {
            return;
        }
        self.set(State::Checking);
        let this = self.clone();
        std::thread::spawn(move || {
            let state = match latest_release() {
                Ok(r)
                    if is_newer(r.version(), env!("CARGO_PKG_VERSION"))
                        && r.asset(ASSET).is_some() =>
                {
                    State::Available(r)
                }
                Ok(_) => State::UpToDate,
                Err(e) => State::Failed(e),
            };
            this.set(state);
            repaint();
        });
    }

    /// Downloads and installs `release`, then starts the new version.
    /// On success the caller should quit right away.
    pub fn install(
        &self,
        release: Release,
        repaint: impl Fn() + Send + 'static,
        on_done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        if self.is_busy() {
            return;
        }
        let total = release.download_size().unwrap_or(0);
        self.set(State::Downloading { done: 0, total });
        let this = self.clone();
        std::thread::spawn(move || {
            let progress = |done: u64, total: u64| {
                this.set(State::Downloading { done, total });
                repaint();
            };
            let res = download_and_swap(&release, &progress);
            repaint();
            if let Err(e) = &res {
                this.set(State::Failed(e.clone()));
            }
            on_done(res);
        });
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .build()
        .into()
}

fn latest_release() -> Result<Release, String> {
    let mut resp = agent()
        .get(LATEST_URL)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?;
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Downloads `url`, reporting `(bytes so far, total)` as it goes.
fn download(url: &str, progress: &dyn Fn(u64, u64)) -> Result<Vec<u8>, String> {
    use std::io::Read;

    let mut resp = agent()
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| e.to_string())?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    if total > MAX_EXE_SIZE {
        return Err("update is suspiciously large".into());
    }

    let mut reader = resp.body_mut().with_config().limit(MAX_EXE_SIZE).reader();
    let mut out = Vec::with_capacity(total as usize);
    let mut buf = [0u8; 64 * 1024];
    let mut last_report = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        let done = out.len() as u64;
        // No need to wake the UI for every 64 KB.
        if done - last_report >= 256 * 1024 {
            last_report = done;
            progress(done, total);
        }
    }
    progress(out.len() as u64, total.max(out.len() as u64));
    Ok(out)
}

fn download_and_swap(release: &Release, progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    let exe_url = release.asset(ASSET).ok_or("release has no kiseki.exe")?;
    let sum_url = release
        .asset(&format!("{ASSET}.sha256"))
        .ok_or("release has no checksum")?;

    let bytes = download(exe_url, progress)?;
    let sum = String::from_utf8_lossy(&download(sum_url, &|_, _| {})?).into_owned();
    let expected = sum
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let actual = hex(&Sha256::digest(&bytes));
    if expected.len() != 64 || expected != actual {
        return Err("checksum mismatch, update cancelled".into());
    }

    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    swap_exe(&current, &bytes).map_err(|e| e.to_string())?;

    std::process::Command::new(&current)
        .arg("--updated")
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn old_path(current: &Path) -> PathBuf {
    current.with_file_name("kiseki.old.exe")
}

fn swap_exe(current: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let new = current.with_extension("exe.new");
    std::fs::write(&new, bytes)?;
    let old = old_path(current);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(current, &old)?;
    if let Err(e) = std::fs::rename(&new, current) {
        // Put things back the way they were.
        let _ = std::fs::rename(&old, current);
        return Err(e);
    }
    Ok(())
}

/// Removes the binary left over from the previous update.
pub fn cleanup_old() {
    if let Ok(current) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_path(&current));
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Compares dotted versions numerically ("0.10.0" > "0.9.3").
/// Anything after a `-` (pre-release tags) is ignored.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.split('-')
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    }
    let (a, b) = (parts(candidate), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// "4.2 MB" / "4,2 МБ" style size for the UI.
pub fn format_size(bytes: u64, ru: bool) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    let s = format!("{mb:.1}");
    if ru {
        format!("{} МБ", s.replace('.', ","))
    } else {
        format!("{s} MB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(format_size(5 * 1024 * 1024 + 300 * 1024, false), "5.3 MB");
        assert_eq!(format_size(5 * 1024 * 1024 + 300 * 1024, true), "5,3 МБ");
    }

    #[test]
    fn version_compare() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0-beta", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn parses_github_payload() {
        let json = r#"{"tag_name":"v0.2.0","html_url":"https://x","assets":[
            {"name":"kiseki.exe","browser_download_url":"https://x/kiseki.exe"},
            {"name":"kiseki.exe.sha256","browser_download_url":"https://x/kiseki.exe.sha256"}]}"#;
        let r: Release = serde_json::from_str(json).unwrap();
        assert_eq!(r.version(), "0.2.0");
        assert_eq!(r.asset("kiseki.exe"), Some("https://x/kiseki.exe"));
    }

    #[test]
    fn swap_replaces_file_and_keeps_old() {
        let dir = std::env::temp_dir().join(format!("kiseki-swap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("kiseki.exe");
        std::fs::write(&exe, b"old").unwrap();
        swap_exe(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(old_path(&exe)).unwrap(), b"old");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
