//! Background GitHub Releases update checker & SHA-256-verified silent installer.

#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::sync::{Arc, Mutex};
#[cfg(target_os = "windows")]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use draftback_win_ipc::UpdateInfoDto;
use sha2::{Digest, Sha256};

#[cfg(target_os = "windows")]
const RELEASES_LATEST_URL: &str =
    "https://github.com/sonnguyen2000-github/draftback/releases/latest";
#[cfg(target_os = "windows")]
const RELEASES_DOWNLOAD_BASE: &str =
    "https://github.com/sonnguyen2000-github/draftback/releases/download";
#[cfg(target_os = "windows")]
const CHECK_INTERVAL_SECS: u64 = 6 * 60 * 60;

#[cfg(target_os = "windows")]
fn hidden_command(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Parses semantic version components from strings like `"v0.1.3"`, `"0.2.0-beta.1"`.
pub fn normalize_version(version: &str) -> Vec<u32> {
    let trimmed = version.trim();
    let core = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let numeric = core.split('-').next().unwrap_or(core);
    numeric
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect()
}

/// Returns `true` if `candidate` is strictly newer than `current`.
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    let a = normalize_version(candidate);
    let b = normalize_version(current);
    let count = a.len().max(b.len());
    for i in 0..count {
        let left = a.get(i).copied().unwrap_or(0);
        let right = b.get(i).copied().unwrap_or(0);
        if left != right {
            return left > right;
        }
    }
    false
}

/// Extracts a release tag (e.g. `"0.1.3"`) from a redirected GitHub `/releases/tag/v0.1.3` URL.
pub fn parse_release_tag_from_url(url: &str) -> Option<String> {
    let marker = "/releases/tag/";
    let idx = url.find(marker)?;
    let raw = url[idx + marker.len()..].trim().trim_end_matches('/');
    let stripped = raw
        .strip_prefix('v')
        .or_else(|| raw.strip_prefix('V'))
        .unwrap_or(raw);
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

/// Verifies `bytes` against an expected lowercase/uppercase hex SHA-256 digest (or `.sha256` file content).
pub fn verify_sha256_hex(bytes: &[u8], expected_sha256_text: &str) -> bool {
    let Some(expected_token) = expected_sha256_text.split_whitespace().next() else {
        return false;
    };
    if expected_token.len() != 64 {
        return false;
    }
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let actual = format!("{:x}", hasher.finalize());
    actual.eq_ignore_ascii_case(expected_token)
}

#[derive(Clone)]
pub struct UpdateChecker {
    state: Arc<Mutex<UpdateInfoDto>>,
}

impl UpdateChecker {
    pub fn new(current_version: &str) -> Self {
        Self {
            state: Arc::new(Mutex::new(UpdateInfoDto {
                current_version: current_version.to_string(),
                latest_version: None,
                release_url: None,
                update_available: false,
                is_checking: false,
                last_checked_ms: None,
                last_error: None,
                is_installing: false,
                install_stage: None,
                install_progress: 0.0,
                install_error: None,
            })),
        }
    }

    pub fn snapshot(&self) -> UpdateInfoDto {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| UpdateInfoDto {
                current_version: env!("CARGO_PKG_VERSION").to_string(),
                latest_version: None,
                release_url: None,
                update_available: false,
                is_checking: false,
                last_checked_ms: None,
                last_error: Some("lock poisoned".to_string()),
                is_installing: false,
                install_stage: None,
                install_progress: 0.0,
                install_error: None,
            })
    }

    #[cfg(target_os = "windows")]
    pub fn start_background_loop<F>(&self, auto_update_enabled: F)
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        let this = self.clone();
        std::thread::Builder::new()
            .name("draftback-win-updater".to_string())
            .spawn(move || {
                loop {
                    this.check_now_sync();
                    if auto_update_enabled() && this.snapshot().update_available {
                        this.install_now_sync();
                    }
                    std::thread::sleep(Duration::from_secs(CHECK_INTERVAL_SECS));
                }
            })
            .ok();
    }

    #[cfg(target_os = "windows")]
    pub fn trigger_check_async(&self) {
        let this = self.clone();
        std::thread::spawn(move || {
            this.check_now_sync();
        });
    }

    #[cfg(target_os = "windows")]
    pub fn trigger_install_async(&self) {
        let this = self.clone();
        std::thread::spawn(move || {
            this.install_now_sync();
        });
    }

    #[cfg(target_os = "windows")]
    fn check_now_sync(&self) {
        if let Ok(mut g) = self.state.lock() {
            if g.is_checking {
                return;
            }
            g.is_checking = true;
            g.last_error = None;
        }

        let ts = now_ms();
        let url = format!("{RELEASES_LATEST_URL}?cb={ts}");
        let output = hidden_command("curl.exe")
            .args(["-fsSLI", "-o", "NUL", "-w", "%{url_effective}", &url])
            .output();

        let mut g = match self.state.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        g.is_checking = false;
        g.last_checked_ms = Some(now_ms());

        match output {
            Ok(out) if out.status.success() => {
                let effective = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if let Some(tag) = parse_release_tag_from_url(&effective) {
                    let newer = is_newer_version(&tag, &g.current_version);
                    g.latest_version = Some(tag.clone());
                    g.release_url = Some(format!(
                        "https://github.com/sonnguyen2000-github/draftback/releases/tag/v{tag}"
                    ));
                    g.update_available = newer;
                } else {
                    g.last_error = Some("could not parse latest release tag".to_string());
                }
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                g.last_error = Some(if err.is_empty() {
                    format!("update check failed (exit {})", out.status)
                } else {
                    err
                });
            }
            Err(err) => {
                g.last_error = Some(format!("failed to invoke curl.exe: {err}"));
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn install_now_sync(&self) {
        let target_ver = {
            let mut g = match self.state.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            if g.is_installing {
                return;
            }
            let Some(ver) = g.latest_version.clone() else {
                g.install_error = Some("no update version available".to_string());
                return;
            };
            g.is_installing = true;
            g.install_stage = Some("Checking winget...".to_string());
            g.install_progress = 0.15;
            g.install_error = None;
            ver
        };

        // Try WinGet first if installed.
        if let Ok(out) = hidden_command("winget.exe")
            .args([
                "upgrade",
                "--id",
                "Draftback.Draftback",
                "--silent",
                "--accept-package-agreements",
                "--accept-source-agreements",
            ])
            .output()
            && out.status.success()
        {
            if let Ok(mut g) = self.state.lock() {
                g.is_installing = false;
                g.install_stage = Some("Updated via WinGet".to_string());
                g.install_progress = 1.0;
            }
            return;
        }

        // Fallback: download NSIS setup + .sha256 from GitHub Releases and verify SHA-256.
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let setup_name = format!("Draftback-v{target_ver}-windows-{arch}-setup.exe");
        let setup_url = format!("{RELEASES_DOWNLOAD_BASE}/v{target_ver}/{setup_name}");
        let sha_url = format!("{setup_url}.sha256");

        let tmp_dir = std::env::temp_dir().join("draftback-update");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let setup_path = tmp_dir.join(&setup_name);
        let sha_path = tmp_dir.join(format!("{setup_name}.sha256"));

        if let Ok(mut g) = self.state.lock() {
            g.install_stage = Some("Downloading installer...".to_string());
            g.install_progress = 0.4;
        }

        let dl_setup = hidden_command("curl.exe")
            .args(["-fsSL", "-o"])
            .arg(&setup_path)
            .arg(&setup_url)
            .status();
        let dl_sha = hidden_command("curl.exe")
            .args(["-fsSL", "-o"])
            .arg(&sha_path)
            .arg(&sha_url)
            .status();

        if !matches!(dl_setup, Ok(s) if s.success()) || !matches!(dl_sha, Ok(s) if s.success()) {
            if let Ok(mut g) = self.state.lock() {
                g.is_installing = false;
                g.install_stage = None;
                g.install_error =
                    Some("failed to download Windows installer or .sha256".to_string());
            }
            return;
        }

        if let Ok(mut g) = self.state.lock() {
            g.install_stage = Some("Verifying SHA-256...".to_string());
            g.install_progress = 0.7;
        }

        let verified = std::fs::read(&setup_path)
            .ok()
            .zip(std::fs::read_to_string(&sha_path).ok())
            .is_some_and(|(bytes, sha)| verify_sha256_hex(&bytes, &sha));

        if !verified {
            let _ = std::fs::remove_file(&setup_path);
            let _ = std::fs::remove_file(&sha_path);
            if let Ok(mut g) = self.state.lock() {
                g.is_installing = false;
                g.install_stage = None;
                g.install_error = Some("installer SHA-256 verification failed".to_string());
            }
            return;
        }

        if let Ok(mut g) = self.state.lock() {
            g.install_stage = Some("Launching silent installer...".to_string());
            g.install_progress = 0.9;
        }

        let spawn_res = std::process::Command::new(&setup_path).arg("/S").spawn();
        if let Ok(mut g) = self.state.lock() {
            g.is_installing = false;
            match spawn_res {
                Ok(_) => {
                    g.install_stage = Some("Installer running".to_string());
                    g.install_progress = 1.0;
                }
                Err(err) => {
                    g.install_stage = None;
                    g.install_error = Some(format!("failed to run installer: {err}"));
                }
            }
        }
    }
}

#[allow(dead_code)]
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_prefixes_and_prerelease() {
        assert!(is_newer_version("v0.2.0", "0.1.3"));
        assert!(is_newer_version("0.1.4", "0.1.3"));
        assert!(!is_newer_version("0.1.3", "0.1.3"));
        assert!(!is_newer_version("0.1.2", "0.1.3"));
        assert!(is_newer_version("1.0.0-rc.1", "0.9.9"));
    }

    #[test]
    fn parses_release_tag_from_github_redirect_url() {
        assert_eq!(
            parse_release_tag_from_url(
                "https://github.com/sonnguyen2000-github/draftback/releases/tag/v0.1.3"
            ),
            Some("0.1.3".to_string())
        );
        assert_eq!(
            parse_release_tag_from_url(
                "https://github.com/sonnguyen2000-github/draftback/releases/latest"
            ),
            None
        );
    }

    #[test]
    fn sha256_verification_accepts_sha256sum_format() {
        let data = b"draftback-windows";
        let mut hasher = Sha256::new();
        hasher.update(data);
        let digest = format!("{:x}  Draftback-setup.exe\n", hasher.finalize());
        assert!(verify_sha256_hex(data, &digest));
        assert!(!verify_sha256_hex(b"tampered", &digest));
        assert!(!verify_sha256_hex(data, "not-a-sha"));
    }
}
