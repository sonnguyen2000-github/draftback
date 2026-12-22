use draftback_core::{FallbackDecoderPreference, StorageSettings, ThemePreference};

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

pub fn tab_after_onboarding(tab: UiTab) -> UiTab {
    if tab == UiTab::Onboarding {
        UiTab::Drafts
    } else {
        tab
    }
}

pub fn is_gnome_desktop(current_desktop: Option<&str>, session_desktop: Option<&str>) -> bool {
    [current_desktop, session_desktop]
        .into_iter()
        .flatten()
        .any(|desktop| desktop.to_ascii_uppercase().contains("GNOME"))
}

use std::path::{Path, PathBuf};

pub fn uninstall_package_command(
    pkexec_available: bool,
) -> Option<(&'static str, &'static [&'static str])> {
    pkexec_available.then_some(("pkexec", &["apt-get", "purge", "-y", "draftback"]))
}

pub fn config_home_from(
    xdg_config_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    xdg_config_home
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })
}

pub fn runtime_draftback_dir(
    xdg_runtime_dir: Option<&std::ffi::OsStr>,
    temp_dir: &Path,
    uid: u32,
) -> PathBuf {
    if let Some(runtime_dir) = xdg_runtime_dir.filter(|path| !path.is_empty()) {
        PathBuf::from(runtime_dir).join("draftback")
    } else {
        temp_dir.join(format!("draftback-{uid}"))
    }
}

pub fn remove_matching_service_files(path: &Path) {
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let entry_path = entry.path();
        if entry.file_name() == "draftback-daemon.service" {
            if entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
            {
                let _ = std::fs::remove_dir_all(&entry_path);
            } else {
                let _ = std::fs::remove_file(&entry_path);
            }
        } else if entry
            .file_type()
            .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
        {
            remove_matching_service_files(&entry_path);
            if entry_path
                .extension()
                .is_some_and(|ext| ext == "wants" || ext == "requires")
            {
                let _ = std::fs::remove_dir(&entry_path);
            }
        }
    }
}

pub fn build_detached_uninstall_cleanup_script(
    stop_daemon: bool,
    systemd_user_dir: Option<&Path>,
    runtime_dir: &Path,
) -> String {
    let mut script = String::from(
        "sleep 1; \
         systemctl --user disable draftback-daemon.service >/dev/null 2>&1 || true; \
         pkill -x draftback-tray >/dev/null 2>&1 || true; ",
    );
    if stop_daemon {
        script.push_str(
            "systemctl --user stop draftback-daemon.service >/dev/null 2>&1 || true; \
             pkill -x draftback-daemon >/dev/null 2>&1 || true; ",
        );
    }
    script.push_str("systemctl --user daemon-reload >/dev/null 2>&1 || true; ");
    if let Some(systemd_dir) = systemd_user_dir {
        let quoted = shell_quote_path(systemd_dir);
        script.push_str(&format!(
            "if [ -d {quoted} ]; then \
                 find {quoted} -maxdepth 4 -name 'draftback-daemon.service' -exec rm -rf {{}} + 2>/dev/null || true; \
                 find {quoted} -maxdepth 2 -type d \\( -name '*.wants' -o -name '*.requires' \\) -exec rmdir {{}} + 2>/dev/null || true; \
             fi; "
        ));
    }
    let quoted_runtime = shell_quote_path(runtime_dir);
    script.push_str(&format!("rm -rf {quoted_runtime} 2>/dev/null || true"));
    script
}

fn shell_quote_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    format!("'{}'", raw.replace('\'', "'\\''"))
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn format_time_hm(timestamp_ms: u64) -> String {
    let seconds = (timestamp_ms / 1000) % 86_400;
    format!("{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60)
}

pub fn onboarding_next(step: u8) -> u8 {
    step.saturating_add(1).min(2)
}

pub fn onboarding_back(step: u8) -> u8 {
    step.saturating_sub(1).min(2)
}

pub fn apply_numeric_setting(settings: &mut StorageSettings, field: &str, value: &str) -> bool {
    let Ok(value) = value.trim().parse::<u64>() else {
        return false;
    };
    match field {
        "ttl_hours" => settings.ttl_hours = value,
        "max_disk_mb" => {
            let Ok(value) = usize::try_from(value) else {
                return false;
            };
            settings.max_disk_mb = value;
        }
        "max_ram_cache_mb" => {
            let Ok(value) = usize::try_from(value) else {
                return false;
            };
            settings.max_ram_cache_mb = value;
        }
        _ => return false,
    }
    *settings = settings.sanitized();
    true
}

pub fn theme_from_index(index: u32) -> ThemePreference {
    match index {
        1 => ThemePreference::Dark,
        2 => ThemePreference::Light,
        _ => ThemePreference::System,
    }
}

pub fn theme_index(theme: ThemePreference) -> u32 {
    match theme {
        ThemePreference::System => 0,
        ThemePreference::Dark => 1,
        ThemePreference::Light => 2,
    }
}

pub fn decoder_from_index(index: u32) -> FallbackDecoderPreference {
    match index {
        1 => FallbackDecoderPreference::Raw,
        2 => FallbackDecoderPreference::Telex,
        3 => FallbackDecoderPreference::Vni,
        4 => FallbackDecoderPreference::Korean,
        5 => FallbackDecoderPreference::Japanese,
        _ => FallbackDecoderPreference::Auto,
    }
}

pub fn decoder_index(decoder: FallbackDecoderPreference) -> u32 {
    match decoder {
        FallbackDecoderPreference::Auto => 0,
        FallbackDecoderPreference::Raw => 1,
        FallbackDecoderPreference::Telex => 2,
        FallbackDecoderPreference::Vni => 3,
        FallbackDecoderPreference::Korean => 4,
        FallbackDecoderPreference::Japanese => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_requested_tab() {
        for (tab, expected) in [
            ("drafts", UiTab::Drafts),
            ("settings", UiTab::Settings),
            ("about", UiTab::About),
            ("onboarding", UiTab::Onboarding),
        ] {
            assert_eq!(parse_tab_args(&["--tab".into(), tab.into()]), expected);
        }
    }

    #[test]
    fn invalid_or_missing_tab_defaults_to_drafts() {
        assert_eq!(parse_tab_args(&[]), UiTab::Drafts);
        assert_eq!(
            parse_tab_args(&["--tab".into(), "other".into()]),
            UiTab::Drafts
        );
        assert_eq!(parse_tab_args(&["--tab".into()]), UiTab::Drafts);
    }

    #[test]
    fn completed_onboarding_never_selects_the_onboarding_page() {
        assert_eq!(tab_after_onboarding(UiTab::Onboarding), UiTab::Drafts);
        assert_eq!(tab_after_onboarding(UiTab::Settings), UiTab::Settings);
        assert_eq!(tab_after_onboarding(UiTab::About), UiTab::About);
    }

    #[test]
    fn detects_gnome_in_either_desktop_environment_variable() {
        assert!(is_gnome_desktop(Some("ubuntu:GNOME"), None));
        assert!(is_gnome_desktop(None, Some("gnome")));
        assert!(!is_gnome_desktop(Some("KDE"), Some("plasma")));
        assert!(!is_gnome_desktop(None, None));
    }

    #[test]
    fn uninstall_command_requires_pkexec_and_uses_noninteractive_apt_args() {
        assert_eq!(uninstall_package_command(false), None);
        assert_eq!(
            uninstall_package_command(true),
            Some(("pkexec", &["apt-get", "purge", "-y", "draftback"][..]))
        );
    }

    #[test]
    fn config_home_prefers_xdg_config_home_over_home() {
        assert_eq!(
            config_home_from(
                Some(std::ffi::OsStr::new("/tmp/xdg-config")),
                Some(std::ffi::OsStr::new("/home/tester")),
            ),
            Some(PathBuf::from("/tmp/xdg-config"))
        );
        assert_eq!(
            config_home_from(
                Some(std::ffi::OsStr::new("")),
                Some(std::ffi::OsStr::new("/home/tester")),
            ),
            Some(PathBuf::from("/home/tester/.config"))
        );
        assert_eq!(config_home_from(None, None), None);
    }

    #[test]
    fn runtime_draftback_dir_prefers_nonempty_xdg_runtime_dir() {
        assert_eq!(
            runtime_draftback_dir(
                Some(std::ffi::OsStr::new("/run/user/502")),
                Path::new("/tmp"),
                502,
            ),
            PathBuf::from("/run/user/502/draftback")
        );
        assert_eq!(
            runtime_draftback_dir(Some(std::ffi::OsStr::new("")), Path::new("/tmp"), 502),
            PathBuf::from("/tmp/draftback-502")
        );
    }

    #[cfg(unix)]
    #[test]
    fn remove_matching_service_files_deletes_dangling_symlinks_and_empty_wants_dir() {
        let base = std::env::temp_dir().join(format!(
            "draftback-ui-service-cleanup-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let wants = base.join("default.target.wants");
        std::fs::create_dir_all(&wants).expect("create wants dir");
        let symlink_path = wants.join("draftback-daemon.service");
        std::os::unix::fs::symlink(
            "/usr/lib/systemd/user/draftback-daemon.service",
            &symlink_path,
        )
        .expect("create dangling symlink");
        let other_wants = base.join("graphical-session.target.wants");
        std::fs::create_dir_all(&other_wants).expect("create other wants dir");
        let keep_file = other_wants.join("other.service");
        std::fs::write(&keep_file, "keep").expect("write keep file");

        remove_matching_service_files(&base);

        assert!(std::fs::symlink_metadata(&symlink_path).is_err());
        assert!(!wants.exists());
        assert!(keep_file.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn detached_cleanup_script_skips_daemon_kill_on_clean_ipc_and_includes_it_on_fallback() {
        let systemd_dir = Path::new("/home/tester/.config/systemd/user");
        let runtime_dir = Path::new("/run/user/502/draftback");

        let clean_script =
            build_detached_uninstall_cleanup_script(false, Some(systemd_dir), runtime_dir);
        assert!(clean_script.starts_with("sleep 1;"));
        assert!(clean_script.contains("systemctl --user disable draftback-daemon.service"));
        assert!(clean_script.contains("pkill -x draftback-tray"));
        assert!(!clean_script.contains("systemctl --user stop draftback-daemon.service"));
        assert!(!clean_script.contains("pkill -x draftback-daemon"));
        assert!(clean_script.contains("'/home/tester/.config/systemd/user'"));
        assert!(clean_script.contains("rm -rf '/run/user/502/draftback'"));

        let fallback_script =
            build_detached_uninstall_cleanup_script(true, Some(systemd_dir), runtime_dir);
        assert!(fallback_script.contains("systemctl --user stop draftback-daemon.service"));
        assert!(fallback_script.contains("pkill -x draftback-daemon"));
    }

    #[test]
    fn formats_sizes_at_binary_unit_boundaries() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn formats_timestamp_as_utc_hour_and_minute() {
        assert_eq!(format_time_hm(3_660_000), "01:01");
        assert_eq!(format_time_hm(86_399_000), "23:59");
    }

    #[test]
    fn onboarding_step_navigation_is_clamped() {
        assert_eq!(onboarding_next(0), 1);
        assert_eq!(onboarding_next(1), 2);
        assert_eq!(onboarding_next(2), 2);
        assert_eq!(onboarding_back(0), 0);
        assert_eq!(onboarding_back(1), 0);
        assert_eq!(onboarding_back(3), 2);
    }

    #[test]
    fn applies_and_sanitizes_supported_numeric_settings() {
        let mut settings = StorageSettings::default();
        assert!(apply_numeric_setting(&mut settings, "ttl_hours", "900"));
        assert_eq!(settings.ttl_hours, 720);
        assert!(apply_numeric_setting(&mut settings, "max_disk_mb", "0"));
        assert_eq!(settings.max_disk_mb, 1);
        assert!(apply_numeric_setting(
            &mut settings,
            "max_ram_cache_mb",
            "1"
        ));
        assert_eq!(settings.max_ram_cache_mb, 2);
    }

    #[test]
    fn rejects_invalid_or_unsupported_setting_values() {
        let mut settings = StorageSettings::default();
        assert!(!apply_numeric_setting(&mut settings, "ttl_hours", "nope"));
        assert!(!apply_numeric_setting(&mut settings, "unknown", "5"));
        assert_eq!(settings, StorageSettings::default());
    }

    #[test]
    fn theme_indices_roundtrip() {
        for (index, theme) in [
            (0, ThemePreference::System),
            (1, ThemePreference::Dark),
            (2, ThemePreference::Light),
        ] {
            assert_eq!(theme_from_index(index), theme);
            assert_eq!(theme_index(theme), index);
        }
    }

    #[test]
    fn decoder_indices_roundtrip() {
        for (index, decoder) in [
            (0, FallbackDecoderPreference::Auto),
            (1, FallbackDecoderPreference::Raw),
            (2, FallbackDecoderPreference::Telex),
            (3, FallbackDecoderPreference::Vni),
            (4, FallbackDecoderPreference::Korean),
            (5, FallbackDecoderPreference::Japanese),
        ] {
            assert_eq!(decoder_from_index(index), decoder);
            assert_eq!(decoder_index(decoder), index);
        }
    }
}
