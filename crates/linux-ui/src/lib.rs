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

pub fn uninstall_package_command(
    pkexec_available: bool,
) -> Option<(&'static str, &'static [&'static str])> {
    pkexec_available.then_some(("pkexec", &["apt-get", "remove", "-y", "draftback"]))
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
    fn uninstall_command_requires_pkexec_and_uses_noninteractive_apt_args() {
        assert_eq!(uninstall_package_command(false), None);
        assert_eq!(
            uninstall_package_command(true),
            Some(("pkexec", &["apt-get", "remove", "-y", "draftback"][..]))
        );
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
