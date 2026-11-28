//! Updates: checks GitHub's release list at startup and every 6 hours; when a
//! newer version exists the UI shows an "Update now" button, which downloads
//! the installer and runs it silently. Uses the curl.exe
//! that ships with Windows 10 (1803+), so no HTTP client crate is needed.

use crate::conn::{lock, Shared};
use anyhow::{bail, Result};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const RELEASES: &str = "https://api.github.com/repos/IamAbood/FreeCam-Phone/releases?per_page=5";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Default)]
pub enum Status {
    /// Up to date, offline, or not checked yet: the UI shows nothing.
    #[default]
    Idle,
    Available {
        version: String,
        url: String,
    },
    Downloading,
    /// The update download/launch failed; the button stays so it can be retried.
    Failed {
        version: String,
        url: String,
        error: String,
    },
}

pub fn spawn(shared: Arc<Shared>) {
    thread::spawn(move || loop {
        let found = curl(&["-sfL", RELEASES])
            .ok()
            .and_then(|body| latest(&String::from_utf8_lossy(&body)))
            .filter(|(v, _)| newer(v, VERSION));
        if let Some((version, url)) = found {
            let mut st = lock(&shared.update);
            if matches!(*st, Status::Idle | Status::Available { .. }) {
                *st = Status::Available { version, url };
            }
            drop(st);
            shared.repaint();
        }
        thread::sleep(Duration::from_secs(6 * 3600));
    });
}

pub fn install(shared: Arc<Shared>, version: String, url: String) {
    *lock(&shared.update) = Status::Downloading;
    shared.repaint();
    thread::spawn(move || {
        let path = std::env::temp_dir().join("FreeCamPhone-Setup-update.exe");
        let r = curl(&["-sfL", "-o", &path.to_string_lossy(), &url]).and_then(|_| {
            // `start` goes through ShellExecute, so the installer's admin prompt works.
            Command::new("cmd")
                .args(["/C", "start", ""])
                .arg(&path)
                .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()?;
            Ok(())
        });
        match r {
            // ponytail: hard exit so the installer can replace the exe; it relaunches the app.
            Ok(()) => std::process::exit(0),
            Err(e) => {
                *lock(&shared.update) = Status::Failed {
                    version,
                    url,
                    error: format!("{e:#}"),
                };
                shared.repaint();
            }
        }
    });
}

fn curl(args: &[&str]) -> Result<Vec<u8>> {
    let exe = std::env::var_os("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32").join("curl.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "curl.exe".into());
    let out = Command::new(exe)
        .args(["--max-time", "300"])
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !out.status.success() {
        bail!(
            "download failed (curl exit {})",
            out.status.code().unwrap_or(-1)
        );
    }
    Ok(out.stdout)
}

/// Newest release in GitHub's release list (newest first): its version and the
/// installer download URL.
fn latest(json: &str) -> Option<(String, String)> {
    let key = "\"tag_name\"";
    let rel = &json[json.find(key)?..];
    let tag = quoted_after(&rel[key.len()..])?;
    let end = rel[key.len()..]
        .find(key)
        .map_or(rel.len(), |i| i + key.len());
    let url = rel[..end]
        .split("\"browser_download_url\"")
        .skip(1)
        .filter_map(quoted_after)
        .find(|u| u.ends_with(".exe"))?;
    Some((tag.trim_start_matches('v').to_string(), url))
}

fn quoted_after(s: &str) -> Option<String> {
    let s = &s[s.find('"')? + 1..];
    Some(s[..s.find('"')?].to_string())
}

fn newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u32> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parse(candidate) > parse(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_newest_installer_and_compares_versions() {
        let json = r#"[{"tag_name": "v0.4.1", "prerelease": true, "assets": [
            {"browser_download_url": "https://x/FreeCamPhone-0.4.1.apk"},
            {"browser_download_url": "https://x/FreeCamPhone-Setup-0.4.1.exe"}]},
          {"tag_name": "v0.4.0", "assets": [
            {"browser_download_url": "https://x/FreeCamPhone-Setup-0.4.0.exe"}]}]"#;
        assert_eq!(
            latest(json),
            Some((
                "0.4.1".into(),
                "https://x/FreeCamPhone-Setup-0.4.1.exe".into()
            ))
        );
        assert!(newer("0.4.1", "0.4.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.4.0", "0.4.0"));
        assert_eq!(latest("[]"), None);
    }
}
