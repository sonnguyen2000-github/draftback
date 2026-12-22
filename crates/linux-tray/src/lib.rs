use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiTab {
    Drafts,
    Settings,
    About,
    Onboarding,
}

impl UiTab {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Drafts => "drafts",
            Self::Settings => "settings",
            Self::About => "about",
            Self::Onboarding => "onboarding",
        }
    }
}

pub fn parse_tab_args(args: &[String]) -> UiTab {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--tab" {
            return match args.next().map(String::as_str) {
                Some("settings") => UiTab::Settings,
                Some("about") => UiTab::About,
                Some("onboarding") => UiTab::Onboarding,
                _ => UiTab::Drafts,
            };
        }
    }
    UiTab::Drafts
}

pub fn pause_menu_label(paused: Option<bool>) -> &'static str {
    match paused {
        Some(true) => "Resume",
        Some(false) => "Pause",
        None => "Pause / Resume (daemon unavailable)",
    }
}

pub fn resolve_binary(
    name: &str,
    current_exe: &Path,
    path: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(sibling) = current_exe.parent().map(|parent| parent.join(name))
        && is_executable_file(&sibling)
    {
        return Some(sibling);
    }

    path.and_then(|path| {
        std::env::split_paths(path)
            .map(|dir| dir.join(name))
            .find(|p| is_executable_file(p))
    })
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && std::fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("draftback-tray-test-{}-{id}", std::process::id()));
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
    fn maps_daemon_pause_state_to_menu_label() {
        assert_eq!(pause_menu_label(Some(false)), "Pause");
        assert_eq!(pause_menu_label(Some(true)), "Resume");
        assert!(pause_menu_label(None).contains("unavailable"));
    }

    #[test]
    fn resolves_ui_binary_next_to_tray_before_path() {
        let temp = TempDir::new();
        let bin_dir = temp.0.join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let tray = bin_dir.join("draftback-tray");
        let ui = bin_dir.join("draftback-ui");
        fs::write(&tray, "").unwrap();
        fs::write(&ui, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tray, fs::Permissions::from_mode(0o755)).unwrap();
            fs::set_permissions(&ui, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path_ui_dir = temp.0.join("path");
        fs::create_dir_all(&path_ui_dir).unwrap();
        let path_ui = path_ui_dir.join("draftback-ui");
        fs::write(&path_ui, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path_ui, fs::Permissions::from_mode(0o755)).unwrap();
        }

        assert_eq!(
            resolve_binary("draftback-ui", &tray, Some(path_ui_dir.as_os_str())),
            Some(ui)
        );
        assert_eq!(
            resolve_binary(
                "draftback-ui",
                &temp.0.join("other-tray"),
                Some(path_ui_dir.as_os_str())
            ),
            Some(path_ui)
        );
        assert_eq!(
            resolve_binary("missing", &tray, Some(path_ui_dir.as_os_str())),
            None
        );
    }

    #[test]
    fn parses_known_tab_args_and_defaults_unknown_values() {
        let cases = [
            (vec!["--tab".into(), "drafts".into()], UiTab::Drafts),
            (vec!["--tab".into(), "settings".into()], UiTab::Settings),
            (vec!["--tab".into(), "about".into()], UiTab::About),
            (vec!["--tab".into(), "onboarding".into()], UiTab::Onboarding),
            (vec!["--tab".into(), "unknown".into()], UiTab::Drafts),
            (vec!["--tab".into()], UiTab::Drafts),
            (vec!["--other".into()], UiTab::Drafts),
        ];
        for (args, expected) in cases {
            assert_eq!(parse_tab_args(&args), expected);
        }
    }
}
