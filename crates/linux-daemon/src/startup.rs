//! Linux per-user process lock and XDG autostart helpers.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const AUTOSTART_FILE: &str = "draftback-tray.desktop";
const AUTOSTART_ENTRY: &str = "[Desktop Entry]\n\
Type=Application\n\
Name=Draftback\n\
Exec=/usr/bin/draftback-tray\n\
X-GNOME-Autostart-enabled=true\n\
NoDisplay=true\n";

/// Holds an advisory `flock` for this user's daemon lifetime.
pub struct SingleInstanceGuard {
    _file: File,
}

impl SingleInstanceGuard {
    pub fn acquire() -> Result<Self, String> {
        Self::acquire_at(&lock_path()?)
    }

    fn acquire_at(path: &Path) -> Result<Self, String> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        ensure_private_dir(parent)?;
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .map_err(|error| format!("failed to open daemon lock {}: {error}", path.display()))?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("failed to secure daemon lock: {error}"))?;

        // flock is released automatically when the file is dropped or the process exits.
        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if result != 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::WouldBlock {
                return Err("another draftback-daemon instance is already running".to_string());
            }
            return Err(format!("failed to lock daemon instance file: {error}"));
        }
        Ok(Self { _file: file })
    }
}

fn lock_path() -> Result<PathBuf, String> {
    Ok(lock_path_from(
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
        &std::env::temp_dir(),
        unsafe { libc::getuid() },
    ))
}

fn lock_path_from(runtime_dir: Option<&std::ffi::OsStr>, temp_dir: &Path, uid: u32) -> PathBuf {
    if let Some(runtime_dir) = runtime_dir.filter(|path| !path.is_empty()) {
        return PathBuf::from(runtime_dir).join("draftback").join("lock");
    }

    temp_dir.join(format!("draftback-{uid}")).join("lock")
}

fn ensure_private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|error| format!("failed to create daemon runtime directory: {error}"))?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("failed to inspect daemon runtime directory: {error}"))?;
    if !metadata.file_type().is_dir() || metadata.uid() != unsafe { libc::getuid() } {
        return Err(format!(
            "refusing to use non-private daemon runtime directory {}",
            path.display()
        ));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("failed to secure daemon runtime directory: {error}"))
}

fn config_home() -> PathBuf {
    config_home_from(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn config_home_from(
    xdg_config_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> PathBuf {
    xdg_config_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"))
}

fn autostart_path(config_home: &Path) -> PathBuf {
    config_home.join("autostart").join(AUTOSTART_FILE)
}

pub fn is_autostart_enabled() -> bool {
    autostart_path(&config_home()).is_file()
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    set_autostart_at(&config_home(), enabled)
}

fn set_autostart_at(config_home: &Path, enabled: bool) -> Result<(), String> {
    let path = autostart_path(config_home);
    if enabled {
        let parent = path.parent().expect("autostart path has parent");
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create XDG autostart directory: {error}"))?;
        fs::write(&path, AUTOSTART_ENTRY)
            .map_err(|error| format!("failed to write autostart entry: {error}"))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("failed to secure autostart entry: {error}"))?;
    } else {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("failed to remove autostart entry: {error}")),
        }
    }
    Ok(())
}

pub fn has_runtime_dir() -> bool {
    has_nonempty_value(std::env::var_os("XDG_RUNTIME_DIR").as_deref())
}

pub fn has_session_bus() -> bool {
    has_nonempty_value(std::env::var_os("DBUS_SESSION_BUS_ADDRESS").as_deref())
}

fn has_nonempty_value(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "draftback-linux-daemon-test-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp directory");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn autostart_creates_xdg_desktop_entry() {
        let temp = TempDir::new();
        set_autostart_at(&temp.0, true).expect("enable autostart");
        let path = autostart_path(&temp.0);
        assert_eq!(
            fs::read_to_string(path).expect("read entry"),
            AUTOSTART_ENTRY
        );
    }

    #[test]
    fn autostart_removes_entry_and_is_idempotent() {
        let temp = TempDir::new();
        set_autostart_at(&temp.0, true).expect("enable");
        set_autostart_at(&temp.0, false).expect("disable");
        set_autostart_at(&temp.0, false).expect("disable again");
        assert!(!autostart_path(&temp.0).exists());
    }

    #[test]
    fn desktop_entry_uses_tray_binary_not_daemon() {
        assert!(AUTOSTART_ENTRY.contains("Exec=/usr/bin/draftback-tray\n"));
        assert!(AUTOSTART_ENTRY.contains("Type=Application\n"));
        assert!(AUTOSTART_ENTRY.contains("X-GNOME-Autostart-enabled=true\n"));
    }

    #[test]
    fn runtime_helpers_treat_empty_environment_values_as_unavailable() {
        assert!(!has_nonempty_value(Some(std::ffi::OsStr::new(""))));
        assert!(!has_nonempty_value(None));
        assert!(has_nonempty_value(Some(std::ffi::OsStr::new(
            "/run/user/1000"
        ))));
    }

    #[test]
    fn lock_is_exclusive_for_same_path_and_released_on_drop() {
        let temp = TempDir::new();
        let path = temp.0.join("lock");
        let first = SingleInstanceGuard::acquire_at(&path).expect("first lock");
        assert!(SingleInstanceGuard::acquire_at(&path).is_err());
        drop(first);
        assert!(SingleInstanceGuard::acquire_at(&path).is_ok());
    }

    #[test]
    fn lock_path_never_uses_an_empty_runtime_directory() {
        let fallback = lock_path_from(Some(std::ffi::OsStr::new("")), Path::new("/tmp"), 123);
        assert_eq!(fallback, PathBuf::from("/tmp/draftback-123/lock"));
        let runtime = lock_path_from(
            Some(std::ffi::OsStr::new("/run/user/123")),
            Path::new("/tmp"),
            123,
        );
        assert_eq!(runtime, PathBuf::from("/run/user/123/draftback/lock"));
    }

    #[test]
    fn xdg_config_home_overrides_home_default() {
        assert_eq!(
            config_home_from(
                Some(std::ffi::OsStr::new("/tmp/xdg")),
                Some(std::ffi::OsStr::new("/home/test"))
            ),
            PathBuf::from("/tmp/xdg")
        );
        assert_eq!(
            config_home_from(None, Some(std::ffi::OsStr::new("/home/test"))),
            PathBuf::from("/home/test/.config")
        );
        assert_eq!(config_home_from(None, None), PathBuf::from(".config"));
    }
}
