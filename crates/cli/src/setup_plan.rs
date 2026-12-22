//! Side-effect-free setup option parsing and policy helpers.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SetupOptions {
    pub(crate) check_only: bool,
    pub(crate) autostart_tray: Option<bool>,
}

pub(crate) fn parse_setup_options(args: &[String]) -> Result<SetupOptions, String> {
    let mut options = SetupOptions {
        check_only: false,
        autostart_tray: None,
    };
    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "--check" => options.check_only = true,
            "--autostart-tray" => options.autostart_tray = Some(true),
            "--no-autostart-tray" => options.autostart_tray = Some(false),
            "--debug" | "--raw" | "--telex" | "--vni" => {}
            other => return Err(format!("unknown setup option: {other}")),
        }
    }
    if options.check_only && options.autostart_tray.is_some() {
        return Err("--check cannot be combined with tray autostart options".to_string());
    }
    if args.iter().any(|arg| arg == "--autostart-tray")
        && args.iter().any(|arg| arg == "--no-autostart-tray")
    {
        return Err("--autostart-tray and --no-autostart-tray are mutually exclusive".to_string());
    }
    Ok(options)
}

pub(crate) fn is_gnome_desktop(
    current_desktop: Option<&str>,
    session_desktop: Option<&str>,
) -> bool {
    [current_desktop, session_desktop]
        .into_iter()
        .flatten()
        .any(|value| value.to_ascii_lowercase().contains("gnome"))
}

pub(crate) fn should_enable_tray_autostart(
    explicit_choice: Option<bool>,
    stdin_is_terminal: bool,
    prompt_answer: Option<&str>,
) -> bool {
    explicit_choice.unwrap_or_else(|| {
        stdin_is_terminal
            && prompt_answer.is_some_and(|answer| {
                matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
            })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckMark {
    Ok,
    Warning,
    Failed,
}

pub(crate) fn render_checklist_item(mark: CheckMark, label: &str, detail: &str) -> String {
    let symbol = match mark {
        CheckMark::Ok => "✓",
        CheckMark::Warning => "⚠",
        CheckMark::Failed => "✗",
    };
    format!("{symbol} {label}: {detail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn setup_options_default_to_interactive_autostart_decision() {
        assert_eq!(
            parse_setup_options(&args(&["setup"])).unwrap(),
            SetupOptions {
                check_only: false,
                autostart_tray: None
            }
        );
    }

    #[test]
    fn setup_options_parse_check_and_explicit_autostart_flags() {
        assert_eq!(
            parse_setup_options(&args(&["setup", "--check"])).unwrap(),
            SetupOptions {
                check_only: true,
                autostart_tray: None
            }
        );
        assert_eq!(
            parse_setup_options(&args(&["setup", "--autostart-tray"])).unwrap(),
            SetupOptions {
                check_only: false,
                autostart_tray: Some(true)
            }
        );
        assert_eq!(
            parse_setup_options(&args(&["setup", "--no-autostart-tray"])).unwrap(),
            SetupOptions {
                check_only: false,
                autostart_tray: Some(false)
            }
        );
    }

    #[test]
    fn setup_options_reject_conflicts_and_unknown_flags() {
        assert!(parse_setup_options(&args(&["setup", "--check", "--autostart-tray"])).is_err());
        assert!(
            parse_setup_options(&args(&["setup", "--autostart-tray", "--no-autostart-tray"]))
                .is_err()
        );
        assert!(parse_setup_options(&args(&["setup", "--mystery"])).is_err());
    }

    #[test]
    fn setup_options_allow_shared_decode_and_debug_flags() {
        assert_eq!(
            parse_setup_options(&args(&["setup", "--debug", "--vni"])).unwrap(),
            SetupOptions {
                check_only: false,
                autostart_tray: None
            }
        );
    }

    #[test]
    fn gnome_detection_is_case_insensitive_across_both_variables() {
        assert!(is_gnome_desktop(Some("ubuntu:GNOME"), None));
        assert!(is_gnome_desktop(None, Some("GNOME")));
        assert!(!is_gnome_desktop(Some("KDE"), Some("plasma")));
        assert!(!is_gnome_desktop(None, None));
    }

    #[test]
    fn tray_autostart_requires_yes_and_terminal_without_explicit_choice() {
        assert!(should_enable_tray_autostart(None, true, Some("y")));
        assert!(should_enable_tray_autostart(None, true, Some(" YES ")));
        assert!(!should_enable_tray_autostart(None, true, Some("")));
        assert!(!should_enable_tray_autostart(None, false, Some("yes")));
        assert!(!should_enable_tray_autostart(None, true, None));
    }

    #[test]
    fn tray_autostart_defaults_to_no_when_prompt_is_unavailable_or_declined() {
        assert!(!should_enable_tray_autostart(None, false, None));
        assert!(!should_enable_tray_autostart(None, true, Some("n")));
        assert!(!should_enable_tray_autostart(None, true, Some("no")));
    }

    #[test]
    fn explicit_tray_autostart_choice_overrides_terminal_and_answer() {
        assert!(should_enable_tray_autostart(Some(true), false, None));
        assert!(!should_enable_tray_autostart(Some(false), true, Some("y")));
    }

    #[test]
    fn checklist_renderer_uses_stable_status_symbols() {
        assert_eq!(
            render_checklist_item(CheckMark::Ok, "evdev", "readable"),
            "✓ evdev: readable"
        );
        assert_eq!(
            render_checklist_item(CheckMark::Warning, "AT-SPI", "not ready"),
            "⚠ AT-SPI: not ready"
        );
        assert_eq!(
            render_checklist_item(CheckMark::Failed, "daemon", "failed"),
            "✗ daemon: failed"
        );
    }
}
