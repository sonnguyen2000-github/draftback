//! `draftback-ui.exe` — On-demand Pure Rust (`iced`) UI helper for Windows.

#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod backend;
mod format;

use std::time::{SystemTime, UNIX_EPOCH};

use draftback_core::{FallbackDecoderPreference, StorageSettings, ThemePreference};
use draftback_win_ipc::{DaemonStatusDto, DraftItemDto, StorageStatsDto, UpdateInfoDto};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{
    button, column, container, horizontal_space, image, pick_list, row, scrollable, text,
    text_input, toggler,
};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Size, Subscription, Task, Theme, window,
};

const APP_ICON_BYTES: &[u8] = include_bytes!("../../app/ui/app-icon.png");
const VIETQR_BYTES: &[u8] = include_bytes!("../../../docs/assets/vietqr.png");
const PAYPAL_QR_BYTES: &[u8] = include_bytes!("../../../docs/assets/paypal-qr.png");

const GITHUB_REPO_URL: &str = "https://github.com/sonnguyen2000-github/draftback";
const PAYPAL_URL: &str = "https://paypal.me/nsonnh";
const VIETQR_ACCOUNT: &str = "19071652424010";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SupportQrMethod {
    VietQr,
    PayPal,
}

fn main() -> iced::Result {
    iced::application("Draftback", App::update, App::view)
        .theme(App::theme)
        .subscription(App::subscription)
        .window(window::Settings {
            size: Size::new(780.0, 580.0),
            min_size: Some(Size::new(720.0, 540.0)),
            icon: window::icon::from_file_data(APP_ICON_BYTES, None).ok(),
            ..Default::default()
        })
        .run_with(App::new)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Drafts,
    Settings,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModeOption {
    Auto,
    Raw,
    Telex,
    Vni,
    Korean,
    Japanese,
}

impl ModeOption {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Raw => "raw",
            Self::Telex => "telex",
            Self::Vni => "vni",
            Self::Korean => "korean",
            Self::Japanese => "japanese",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Raw => "Raw",
            Self::Telex => "Telex",
            Self::Vni => "VNI",
            Self::Korean => "Korean",
            Self::Japanese => "Japanese",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ThemeChoice(ThemePreference);

impl std::fmt::Display for ThemeChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            ThemePreference::System => write!(f, "System"),
            ThemePreference::Dark => write!(f, "Dark"),
            ThemePreference::Light => write!(f, "Light"),
        }
    }
}

const THEME_CHOICES: &[ThemeChoice] = &[
    ThemeChoice(ThemePreference::System),
    ThemeChoice(ThemePreference::Dark),
    ThemeChoice(ThemePreference::Light),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DecoderChoice(FallbackDecoderPreference);

impl std::fmt::Display for DecoderChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            FallbackDecoderPreference::Auto => write!(f, "Auto (Live IME)"),
            FallbackDecoderPreference::Raw => write!(f, "Raw"),
            FallbackDecoderPreference::Telex => write!(f, "Vietnamese (Telex)"),
            FallbackDecoderPreference::Vni => write!(f, "Vietnamese (VNI)"),
            FallbackDecoderPreference::Korean => write!(f, "Korean (2-Set)"),
            FallbackDecoderPreference::Japanese => write!(f, "Japanese (Romaji)"),
        }
    }
}

const DECODER_CHOICES: &[DecoderChoice] = &[
    DecoderChoice(FallbackDecoderPreference::Auto),
    DecoderChoice(FallbackDecoderPreference::Raw),
    DecoderChoice(FallbackDecoderPreference::Telex),
    DecoderChoice(FallbackDecoderPreference::Vni),
    DecoderChoice(FallbackDecoderPreference::Korean),
    DecoderChoice(FallbackDecoderPreference::Japanese),
];

#[derive(Debug, Clone)]
enum Message {
    SelectTab(Tab),
    SearchChanged(String),
    SelectMode(ModeOption),
    SelectDraft(usize),
    CopySelected(bool),
    DeleteSelected,
    TogglePause,
    QuitAll,
    CloseWindow,
    // Onboarding
    OnboardingNext,
    OnboardingBack,
    OnboardingFinish,
    // Settings
    TtlChanged(String),
    MaxDiskChanged(String),
    MaxRamChanged(String),
    ToggleOpenAtLogin(bool),
    ToggleRunElevated(bool),
    ToggleAutoUpdate(bool),
    ToggleIgnoreAlt(bool),
    ToggleShowAdvanced(bool),
    SelectTheme(ThemeChoice),
    SelectDefaultDecoder(DecoderChoice),
    PruneNow,
    RequestClearAll,
    ConfirmClearAll,
    CancelClearAll,
    RequestUninstall,
    ConfirmUninstall,
    CancelUninstall,
    // About & Support
    CheckUpdate,
    InstallUpdate,
    OpenRepo,
    OpenBugReport,
    CopyDiagnostics,
    SelectSupportQr(SupportQrMethod),
    CopyBankAccount,
    OpenPayPal,
    RefreshAll,
}

struct App {
    active_tab: Tab,
    search_id: text_input::Id,
    search_query: String,
    decode_mode: ModeOption,
    drafts: Vec<DraftItemDto>,
    selected_idx: usize,
    status: Option<DaemonStatusDto>,
    stats: Option<StorageStatsDto>,
    settings: StorageSettings,
    update: Option<UpdateInfoDto>,
    onboarding_completed: bool,
    onboarding_step: u8,
    ttl_input: String,
    disk_input: String,
    ram_input: String,
    confirm_clear_all: bool,
    confirm_uninstall: bool,
    toast: Option<String>,
    error_banner: Option<String>,
    support_qr_method: SupportQrMethod,
    app_icon: image::Handle,
    vietqr_img: image::Handle,
    paypal_img: image::Handle,
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut active_tab = Tab::Drafts;
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if arg == "--tab"
                && let Some(tab) = iter.next()
            {
                active_tab = match tab.as_str() {
                    "settings" => Tab::Settings,
                    "about" => Tab::About,
                    _ => Tab::Drafts,
                };
            }
        }
        let force_onboarding = args.iter().any(|a| a == "--onboarding");

        let status = backend::fetch_status().ok();
        let onboarding = backend::fetch_onboarding().ok();
        let stats = backend::fetch_stats().ok();
        let update = backend::fetch_update().ok();
        let settings = stats.as_ref().map(|s| s.settings).unwrap_or_default();

        let onboarding_completed = if force_onboarding {
            false
        } else {
            onboarding.as_ref().map(|o| o.completed).unwrap_or(true)
        };
        let onboarding_step = if force_onboarding {
            0
        } else {
            onboarding.as_ref().map(|o| o.step).unwrap_or(0)
        };

        let drafts = backend::list_drafts(String::new(), "auto".to_string(), 120).unwrap_or_default();
        let error_banner = if status.is_none() {
            Some("Daemon is not running. Start draftback-daemon.exe to capture drafts.".to_string())
        } else {
            None
        };

        let search_id = text_input::Id::new("draftback-search");
        let focus_task = if onboarding_completed && active_tab == Tab::Drafts {
            text_input::focus(search_id.clone())
        } else {
            Task::none()
        };

        let app = Self {
            active_tab,
            search_id,
            search_query: String::new(),
            decode_mode: ModeOption::Auto,
            drafts,
            selected_idx: 0,
            status,
            stats,
            settings,
            update,
            onboarding_completed,
            onboarding_step,
            ttl_input: settings.ttl_hours.to_string(),
            disk_input: settings.max_disk_mb.to_string(),
            ram_input: settings.max_ram_cache_mb.to_string(),
            confirm_clear_all: false,
            confirm_uninstall: false,
            toast: None,
            error_banner,
            support_qr_method: SupportQrMethod::VietQr,
            app_icon: image::Handle::from_bytes(APP_ICON_BYTES),
            vietqr_img: image::Handle::from_bytes(VIETQR_BYTES),
            paypal_img: image::Handle::from_bytes(PAYPAL_QR_BYTES),
        };

        (app, focus_task)
    }

    fn theme(&self) -> Theme {
        match self.settings.theme {
            ThemePreference::Dark => Theme::Dark,
            ThemePreference::Light => Theme::Light,
            ThemePreference::System => {
                if backend::system_prefers_dark() {
                    Theme::Dark
                } else {
                    Theme::Light
                }
            }
        }
    }

    fn is_dark(&self) -> bool {
        matches!(self.theme(), Theme::Dark)
    }

    fn subscription(&self) -> Subscription<Message> {
        keyboard::on_key_press(|key, modifiers| match key.as_ref() {
            Key::Named(Named::Escape) => Some(Message::CloseWindow),
            Key::Named(Named::ArrowUp) => Some(Message::SelectDraft(usize::MAX)),
            Key::Named(Named::ArrowDown) => Some(Message::SelectDraft(usize::MAX - 1)),
            Key::Named(Named::Enter) => Some(Message::CopySelected(true)),
            Key::Named(Named::Delete) => Some(Message::DeleteSelected),
            Key::Character("w") if modifiers.control() => Some(Message::CloseWindow),
            Key::Character("c") if modifiers.control() => Some(Message::CopySelected(false)),
            _ => None,
        })
    }

    fn reload_drafts(&mut self) {
        match backend::list_drafts(
            self.search_query.clone(),
            self.decode_mode.as_str().to_string(),
            120,
        ) {
            Ok(list) => {
                self.drafts = list;
                if self.selected_idx >= self.drafts.len() {
                    self.selected_idx = self.drafts.len().saturating_sub(1);
                }
                self.error_banner = None;
            }
            Err(err) => {
                self.error_banner = Some(err);
            }
        }
    }

    fn refresh_metadata(&mut self) {
        self.status = backend::fetch_status().ok();
        self.stats = backend::fetch_stats().ok();
        if let Some(ref st) = self.stats {
            self.settings = st.settings;
        }
        self.update = backend::fetch_update().ok();
    }

    fn save_settings(&mut self) {
        match backend::update_settings(self.settings) {
            Ok(saved) => {
                self.settings = saved;
                self.ttl_input = saved.ttl_hours.to_string();
                self.disk_input = saved.max_disk_mb.to_string();
                self.ram_input = saved.max_ram_cache_mb.to_string();
                self.refresh_metadata();
                self.toast = Some("Settings saved".to_string());
            }
            Err(err) => {
                self.error_banner = Some(err);
            }
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectTab(tab) => {
                self.active_tab = tab;
                self.toast = None;
                self.confirm_clear_all = false;
                self.refresh_metadata();
                if tab == Tab::Drafts {
                    self.reload_drafts();
                    return text_input::focus(self.search_id.clone());
                }
            }
            Message::SearchChanged(q) => {
                self.search_query = q;
                self.selected_idx = 0;
                self.reload_drafts();
            }
            Message::SelectMode(mode) => {
                self.decode_mode = mode;
                self.reload_drafts();
            }
            Message::SelectDraft(idx) => {
                if !self.drafts.is_empty() {
                    if idx == usize::MAX {
                        self.selected_idx = self.selected_idx.saturating_sub(1);
                    } else if idx == usize::MAX - 1 {
                        self.selected_idx = (self.selected_idx + 1).min(self.drafts.len() - 1);
                    } else if idx < self.drafts.len() {
                        self.selected_idx = idx;
                    }
                }
            }
            Message::CopySelected(close_after) => {
                if self.active_tab == Tab::Drafts
                    && self.onboarding_completed
                    && let Some(draft) = self.drafts.get(self.selected_idx)
                    && let Ok(mut cb) = arboard::Clipboard::new()
                    && cb.set_text(draft.text.clone()).is_ok()
                {
                    self.toast = Some("Copied to clipboard!".to_string());
                    if close_after {
                        backend::trim_memory();
                        return window::get_latest().and_then(window::close);
                    }
                }
            }
            Message::DeleteSelected => {
                if self.active_tab == Tab::Drafts
                    && self.onboarding_completed
                    && let Some(draft) = self.drafts.get(self.selected_idx)
                {
                    let id = draft.id;
                    if let Err(err) = backend::delete_draft(id) {
                        self.error_banner = Some(err);
                    } else {
                        self.reload_drafts();
                        self.refresh_metadata();
                        self.toast = Some("Draft deleted".to_string());
                    }
                }
            }
            Message::TogglePause => {
                let currently_paused = self.status.as_ref().is_some_and(|s| s.paused);
                if let Err(err) = backend::set_paused(!currently_paused) {
                    self.error_banner = Some(err);
                } else {
                    self.refresh_metadata();
                }
            }
            Message::QuitAll => {
                backend::quit_daemon();
                return window::get_latest().and_then(window::close);
            }
            Message::CloseWindow => {
                backend::trim_memory();
                return window::get_latest().and_then(window::close);
            }
            Message::OnboardingNext => {
                let next = (self.onboarding_step + 1).min(2);
                self.onboarding_step = next;
                let _ = backend::set_onboarding_step(next);
                self.refresh_metadata();
            }
            Message::OnboardingBack => {
                let prev = self.onboarding_step.saturating_sub(1);
                self.onboarding_step = prev;
                let _ = backend::set_onboarding_step(prev);
            }
            Message::OnboardingFinish => {
                let _ = backend::complete_onboarding();
                self.onboarding_completed = true;
                self.active_tab = Tab::Drafts;
                self.refresh_metadata();
                self.reload_drafts();
                return text_input::focus(self.search_id.clone());
            }
            Message::TtlChanged(val) => {
                self.ttl_input = val.clone();
                if let Ok(parsed) = val.trim().parse::<u64>() {
                    self.settings.ttl_hours = parsed;
                    self.save_settings();
                }
            }
            Message::MaxDiskChanged(val) => {
                self.disk_input = val.clone();
                if let Ok(parsed) = val.trim().parse::<usize>() {
                    self.settings.max_disk_mb = parsed;
                    self.save_settings();
                }
            }
            Message::MaxRamChanged(val) => {
                self.ram_input = val.clone();
                if let Ok(parsed) = val.trim().parse::<usize>() {
                    self.settings.max_ram_cache_mb = parsed;
                    self.save_settings();
                }
            }
            Message::ToggleOpenAtLogin(v) => {
                match backend::set_open_at_login(v) {
                    Ok(()) => {
                        self.settings.open_at_login = v;
                        self.toast = Some(if v {
                            "Enabled Open at login"
                        } else {
                            "Disabled Open at login"
                        }.to_string());
                    }
                    Err(err) => self.error_banner = Some(err),
                }
            }
            Message::ToggleRunElevated(v) => {
                match backend::set_elevated_mode(v) {
                    Ok(()) => {
                        self.settings.run_elevated = v;
                        self.toast = Some(if v {
                            "Elevated Task configured (takes effect on next logon/relaunch)"
                        } else {
                            "Elevated Task removed"
                        }.to_string());
                    }
                    Err(err) => self.error_banner = Some(err),
                }
            }
            Message::ToggleAutoUpdate(v) => {
                self.settings.auto_update = v;
                self.save_settings();
            }
            Message::ToggleIgnoreAlt(v) => {
                self.settings.ignore_option_shortcuts = v;
                self.save_settings();
            }
            Message::ToggleShowAdvanced(v) => {
                self.settings.show_advanced = v;
                self.save_settings();
            }
            Message::SelectTheme(choice) => {
                self.settings.theme = choice.0;
                self.save_settings();
            }
            Message::SelectDefaultDecoder(choice) => {
                self.settings.fallback_decoder = choice.0;
                self.save_settings();
                self.reload_drafts();
            }
            Message::PruneNow => {
                match backend::prune_now() {
                    Ok(stats) => {
                        self.refresh_metadata();
                        self.reload_drafts();
                        self.toast = Some(format!(
                            "Pruned {} expired, {} over-quota",
                            stats.expired_deleted, stats.cap_deleted
                        ));
                    }
                    Err(err) => self.error_banner = Some(err),
                }
            }
            Message::RequestClearAll => {
                self.confirm_clear_all = true;
            }
            Message::CancelClearAll => {
                self.confirm_clear_all = false;
            }
            Message::ConfirmClearAll => {
                self.confirm_clear_all = false;
                match backend::clear_all() {
                    Ok(()) => {
                        self.refresh_metadata();
                        self.reload_drafts();
                        self.toast = Some("All drafts cleared".to_string());
                    }
                    Err(err) => self.error_banner = Some(err),
                }
            }
            Message::RequestUninstall => {
                self.confirm_uninstall = true;
            }
            Message::CancelUninstall => {
                self.confirm_uninstall = false;
            }
            Message::ConfirmUninstall => {
                self.confirm_uninstall = false;
                backend::uninstall_app();
                return window::get_latest().and_then(window::close);
            }
            Message::CheckUpdate => {
                match backend::check_update() {
                    Ok(upd) => {
                        self.update = Some(upd);
                        self.toast = Some("Checking GitHub Releases...".to_string());
                    }
                    Err(err) => self.error_banner = Some(err),
                }
            }
            Message::InstallUpdate => {
                match backend::install_update() {
                    Ok(upd) => {
                        self.update = Some(upd);
                        self.toast = Some("Update installation started".to_string());
                    }
                    Err(err) => self.error_banner = Some(err),
                }
            }
            Message::OpenRepo => {
                backend::open_external_url(GITHUB_REPO_URL);
            }
            Message::OpenBugReport => {
                let url = format!("{GITHUB_REPO_URL}/issues/new?title=Windows%20Bug%20Report");
                backend::open_external_url(&url);
            }
            Message::CopyDiagnostics => {
                let diag = format::build_diagnostics_text(
                    env!("CARGO_PKG_VERSION"),
                    self.status.as_ref(),
                    self.stats.as_ref(),
                );
                if let Ok(mut cb) = arboard::Clipboard::new()
                    && cb.set_text(diag).is_ok()
                {
                    self.toast = Some("Diagnostics copied!".to_string());
                }
            }
            Message::SelectSupportQr(method) => {
                self.support_qr_method = method;
            }
            Message::CopyBankAccount => {
                if let Ok(mut cb) = arboard::Clipboard::new()
                    && cb.set_text(VIETQR_ACCOUNT.to_string()).is_ok()
                {
                    self.toast = Some("Account number copied!".to_string());
                }
            }
            Message::OpenPayPal => {
                backend::open_external_url(PAYPAL_URL);
            }
            Message::RefreshAll => {
                self.refresh_metadata();
                self.reload_drafts();
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let dark = self.is_dark();
        let bg = if dark {
            Color::from_rgb8(24, 24, 27)
        } else {
            Color::from_rgb8(248, 248, 250)
        };

        let content: Element<'_, Message> = if !self.onboarding_completed {
            self.view_onboarding(dark)
        } else {
            column![
                self.view_header(dark),
                self.view_banners(dark),
                match self.active_tab {
                    Tab::Drafts => self.view_drafts(dark),
                    Tab::Settings => self.view_settings(dark),
                    Tab::About => self.view_about(dark),
                }
            ]
            .spacing(10)
            .padding(14)
            .into()
        };

        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(bg)),
                ..Default::default()
            })
            .into()
    }

    fn view_header(&self, dark: bool) -> Element<'_, Message> {
        let paused = self.status.as_ref().is_some_and(|s| s.paused);

        let tab_btn = |label: &'static str, target: Tab| {
            let active = self.active_tab == target;
            button(text(label).size(13))
                .padding([6, 14])
                .on_press(Message::SelectTab(target))
                .style(move |theme, status| {
                    if active {
                        button::primary(theme, status)
                    } else {
                        button::secondary(theme, status)
                    }
                })
        };

        let pause_label = if paused { "Resume" } else { "Pause" };
        let pause_btn = button(text(pause_label).size(13))
            .padding([6, 12])
            .on_press(Message::TogglePause);

        let quit_btn = button(text("Quit").size(13))
            .padding([6, 12])
            .on_press(Message::QuitAll)
            .style(button::danger);

        let header_bg = if dark {
            Color::from_rgb8(34, 34, 38)
        } else {
            Color::from_rgb8(238, 238, 242)
        };

        container(
            row![
                image(self.app_icon.clone()).width(22).height(22),
                text("Draftback").size(15),
                horizontal_space(),
                row![
                    tab_btn("Drafts", Tab::Drafts),
                    tab_btn("Settings", Tab::Settings),
                    tab_btn("About", Tab::About),
                ]
                .spacing(6),
                horizontal_space(),
                pause_btn,
                quit_btn,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([8, 12])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(header_bg)),
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
    }

    fn view_banners(&self, _dark: bool) -> Element<'_, Message> {
        let mut col = column![].spacing(4);
        if let Some(ref err) = self.error_banner {
            col = col.push(
                container(
                    row![
                        text(err).size(12).color(Color::from_rgb8(239, 68, 68)),
                        horizontal_space(),
                        button(text("Retry").size(11))
                            .padding([3, 8])
                            .on_press(Message::RefreshAll),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill),
            );
        }
        if let Some(ref msg) = self.toast {
            col = col.push(
                container(text(msg).size(12).color(Color::from_rgb8(34, 197, 94)))
                    .padding([4, 10]),
            );
        }
        col.into()
    }

    fn view_onboarding(&self, dark: bool) -> Element<'_, Message> {
        let card_bg = if dark {
            Color::from_rgb8(34, 34, 38)
        } else {
            Color::WHITE
        };

        let body: Element<'_, Message> = match self.onboarding_step {
            0 => column![
                image(self.app_icon.clone()).width(56).height(56),
                text("Welcome to Draftback for Windows").size(22),
                text("Local-first, open-source draft recovery. Every keystroke and text snapshot stays 100% on your PC — never uploaded anywhere.")
                    .size(14),
                text("Press Ctrl+Shift+D anytime to search and recover unsaved text.").size(13),
            ]
            .spacing(12)
            .align_x(Alignment::Center)
            .into(),
            1 => {
                let store_ready = self.status.as_ref().is_some_and(|s| s.store_ready);
                column![
                    text("Encrypted Local Vault").size(20),
                    text("Drafts are stored in SQLite + FTS5 encrypted with SQLCipher. Your encryption key is generated locally and protected by Windows Credential Manager.")
                        .size(14),
                    text(if store_ready {
                        "Vault status: Ready (Encrypted)"
                    } else {
                        "Vault will be initialized when you proceed to Step 3."
                    })
                    .size(13)
                    .color(Color::from_rgb8(34, 197, 94)),
                ]
                .spacing(12)
                .into()
            }
            _ => column![
                text("Startup & Capture Options").size(20),
                toggler(self.settings.open_at_login)
                    .label("Open Draftback at Windows login")
                    .on_toggle(Message::ToggleOpenAtLogin),
                toggler(self.settings.run_elevated)
                    .label("Capture Administrator windows (Elevated Scheduled Task, 1-time UAC)")
                    .on_toggle(Message::ToggleRunElevated),
                toggler(self.settings.auto_update)
                    .label("Automatically install verified GitHub Releases updates")
                    .on_toggle(Message::ToggleAutoUpdate),
            ]
            .spacing(14)
            .into(),
        };

        let nav = row![
            if self.onboarding_step > 0 {
                button(text("Back").size(13))
                    .padding([8, 16])
                    .on_press(Message::OnboardingBack)
            } else {
                button(text("Back").size(13)).padding([8, 16])
            },
            horizontal_space(),
            text(format!("Step {} of 3", self.onboarding_step + 1)).size(12),
            horizontal_space(),
            if self.onboarding_step < 2 {
                button(text("Continue").size(13))
                    .padding([8, 18])
                    .on_press(Message::OnboardingNext)
                    .style(button::primary)
            } else {
                button(text("Finish Setup").size(13))
                    .padding([8, 18])
                    .on_press(Message::OnboardingFinish)
                    .style(button::primary)
            },
        ]
        .align_y(Alignment::Center);

        container(
            container(
                column![body, horizontal_space(), nav]
                    .spacing(20)
                    .padding(28),
            )
            .max_width(600)
            .padding(8)
            .style(move |_| container::Style {
                background: Some(Background::Color(card_bg)),
                border: Border {
                    radius: 12.0.into(),
                    width: 1.0,
                    color: Color::from_rgba(0.5, 0.5, 0.5, 0.2),
                },
                ..Default::default()
            }),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    }

    fn view_drafts(&self, dark: bool) -> Element<'_, Message> {
        let search_bar = text_input("Search drafts (FTS5)...", &self.search_query)
            .id(self.search_id.clone())
            .on_input(Message::SearchChanged)
            .padding(8)
            .width(Length::Fill);

        let modes: &[ModeOption] = if self.settings.show_advanced {
            &[
                ModeOption::Auto,
                ModeOption::Raw,
                ModeOption::Telex,
                ModeOption::Vni,
                ModeOption::Korean,
                ModeOption::Japanese,
            ]
        } else {
            &[ModeOption::Auto, ModeOption::Raw]
        };

        let mut mode_row = row![].spacing(4);
        for &m in modes {
            let active = self.decode_mode == m;
            mode_row = mode_row.push(
                button(text(m.label()).size(12))
                    .padding([6, 10])
                    .on_press(Message::SelectMode(m))
                    .style(move |t, s| {
                        if active {
                            button::primary(t, s)
                        } else {
                            button::secondary(t, s)
                        }
                    }),
            );
        }

        let top_controls = row![search_bar, mode_row]
            .spacing(8)
            .align_y(Alignment::Center);

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);

        let mut list_col = column![].spacing(4);
        let mut last_group: Option<String> = None;

        for (idx, item) in self.drafts.iter().enumerate() {
            let group = format::group_label_for_timestamp(item.updated_at_ms, now_ms);
            if last_group.as_ref() != Some(&group) {
                list_col = list_col.push(
                    text(group.clone())
                        .size(11)
                        .color(Color::from_rgb8(130, 130, 140)),
                );
                last_group = Some(group);
            }

            let selected = idx == self.selected_idx;
            let preview_line: String = item
                .text
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(42)
                .collect();
            let badge = if item.source == "ax" { "UIA" } else { "KEY" };
            let time_str = format::format_time_hm(item.updated_at_ms);

            let card = button(
                column![
                    row![
                        text(&item.app_name).size(13),
                        horizontal_space(),
                        text(format!("{badge} · {time_str}")).size(11),
                    ],
                    text(preview_line).size(12),
                ]
                .spacing(2),
            )
            .padding([8, 10])
            .width(Length::Fill)
            .on_press(Message::SelectDraft(idx))
            .style(move |t, s| {
                if selected {
                    button::primary(t, s)
                } else {
                    button::secondary(t, s)
                }
            });

            list_col = list_col.push(card);
        }

        if self.drafts.is_empty() {
            list_col = list_col.push(
                container(text("No drafts found yet. Start typing in any app!").size(13))
                    .padding(16),
            );
        }

        let left_pane = scrollable(list_col)
            .width(Length::Fixed(275.0))
            .height(Length::Fill);

        let pane_bg = if dark {
            Color::from_rgb8(32, 32, 36)
        } else {
            Color::WHITE
        };

        let right_pane: Element<'_, Message> = if let Some(sel) = self.drafts.get(self.selected_idx) {
            let meta = format!(
                "{} ({}) · {}",
                sel.app_name,
                sel.bundle_id.as_deref().unwrap_or("-"),
                sel.window_title.as_deref().unwrap_or("-")
            );
            let actions = row![
                button(text("Copy & Close (Enter)").size(12))
                    .padding([6, 12])
                    .on_press(Message::CopySelected(true))
                    .style(button::primary),
                button(text("Copy (Ctrl+C)").size(12))
                    .padding([6, 12])
                    .on_press(Message::CopySelected(false)),
                horizontal_space(),
                button(text("Delete (Del)").size(12))
                    .padding([6, 10])
                    .on_press(Message::DeleteSelected)
                    .style(button::danger),
            ]
            .spacing(8);

            container(
                column![
                    text(meta).size(12).color(Color::from_rgb8(130, 130, 140)),
                    scrollable(text(&sel.text).size(14))
                        .width(Length::Fill)
                        .height(Length::Fill),
                    actions,
                ]
                .spacing(10)
                .padding(12),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(pane_bg)),
                border: Border {
                    radius: 8.0.into(),
                    width: 1.0,
                    color: Color::from_rgba(0.5, 0.5, 0.5, 0.18),
                },
                ..Default::default()
            })
            .into()
        } else {
            container(text("Select a draft to preview").size(13))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into()
        };

        let split = row![left_pane, right_pane]
            .spacing(12)
            .height(Length::Fill);

        column![top_controls, split].spacing(10).height(Length::Fill).into()
    }

    fn view_settings(&self, dark: bool) -> Element<'_, Message> {
        let stats_line = if let Some(ref st) = self.stats {
            format!(
                "{} drafts · Text {} · DB {}",
                st.draft_count,
                format::format_bytes(st.total_text_bytes as u64),
                format::format_bytes(st.db_file_bytes)
            )
        } else {
            "Storage stats unavailable".to_string()
        };

        let clear_ctrl: Element<'_, Message> = if self.confirm_clear_all {
            row![
                button(text("Confirm Clear?").size(12))
                    .padding([6, 12])
                    .on_press(Message::ConfirmClearAll)
                    .style(button::danger),
                button(text("Cancel").size(12))
                    .padding([6, 10])
                    .on_press(Message::CancelClearAll),
            ]
            .spacing(6)
            .into()
        } else {
            button(text("Clear All").size(12))
                .padding([6, 12])
                .on_press(Message::RequestClearAll)
                .style(button::danger)
                .into()
        };

        let uninstall_ctrl: Element<'_, Message> = if self.confirm_uninstall {
            row![
                button(text("Confirm Uninstall?").size(12))
                    .padding([6, 12])
                    .on_press(Message::ConfirmUninstall)
                    .style(button::danger),
                button(text("Cancel").size(12))
                    .padding([6, 10])
                    .on_press(Message::CancelUninstall),
            ]
            .spacing(6)
            .into()
        } else {
            button(text("Uninstall").size(12))
                .padding([6, 14])
                .on_press(Message::RequestUninstall)
                .style(button::danger)
                .into()
        };

        let muted = Color::from_rgb8(130, 130, 140);
        let div_color = if dark {
            Color::from_rgba(1.0, 1.0, 1.0, 0.08)
        } else {
            Color::from_rgba(0.0, 0.0, 0.0, 0.08)
        };
        let divider = move || -> Element<'_, Message> {
            container(horizontal_space())
                .width(Length::Fill)
                .height(Length::Fixed(1.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(div_color)),
                    ..Default::default()
                })
                .into()
        };

        fn setting_row<'a>(
            title: &'static str,
            subtitle: String,
            muted: Color,
            control: Element<'a, Message>,
        ) -> Element<'a, Message> {
            row![
                column![
                    text(title).size(13),
                    text(subtitle).size(11).color(muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                control,
            ]
            .spacing(16)
            .align_y(Alignment::Center)
            .into()
        }

        fn section_card<'a>(
            dark: bool,
            danger: bool,
            body: Element<'a, Message>,
        ) -> Element<'a, Message> {
            let bg = if dark {
                Color::from_rgb8(34, 34, 38)
            } else {
                Color::WHITE
            };
            let border_color = if danger {
                Color::from_rgba(0.94, 0.27, 0.27, 0.45)
            } else if dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.08)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.10)
            };
            container(body)
                .padding(14)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(bg)),
                    border: Border {
                        radius: 10.0.into(),
                        width: 1.0,
                        color: border_color,
                    },
                    ..Default::default()
                })
                .into()
        }

        let storage_card = section_card(
            dark,
            false,
            column![
                setting_row(
                    "Retention TTL (hours)",
                    "Automatically delete drafts older than this window (1–720)".to_string(),
                    muted,
                    text_input("48", &self.ttl_input)
                        .on_input(Message::TtlChanged)
                        .width(Length::Fixed(80.0))
                        .into(),
                ),
                divider(),
                setting_row(
                    "Max Disk (MB)",
                    "Database size cap before oldest drafts are pruned (1–1024)".to_string(),
                    muted,
                    text_input("50", &self.disk_input)
                        .on_input(Message::MaxDiskChanged)
                        .width(Length::Fixed(80.0))
                        .into(),
                ),
                divider(),
                setting_row(
                    "Max RAM Cache (MB)",
                    "SQLite page cache budget (2–256)".to_string(),
                    muted,
                    text_input("16", &self.ram_input)
                        .on_input(Message::MaxRamChanged)
                        .width(Length::Fixed(80.0))
                        .into(),
                ),
                divider(),
                setting_row(
                    "Vault Usage",
                    stats_line,
                    muted,
                    row![
                        button(text("Prune Now").size(12))
                            .padding([6, 12])
                            .on_press(Message::PruneNow),
                        clear_ctrl,
                    ]
                    .spacing(8)
                    .into(),
                ),
            ]
            .spacing(10)
            .into(),
        );

        let windows_card = section_card(
            dark,
            false,
            column![
                setting_row(
                    "Open at login",
                    "Start Draftback automatically when signing in to Windows".to_string(),
                    muted,
                    toggler(self.settings.open_at_login)
                        .on_toggle(Message::ToggleOpenAtLogin)
                        .into(),
                ),
                divider(),
                setting_row(
                    "Capture Administrator windows",
                    "Use an elevated Scheduled Task (prompts UAC once when toggled)".to_string(),
                    muted,
                    toggler(self.settings.run_elevated)
                        .on_toggle(Message::ToggleRunElevated)
                        .into(),
                ),
                divider(),
                setting_row(
                    "Auto-update",
                    "Automatically install SHA-256 verified GitHub Releases".to_string(),
                    muted,
                    toggler(self.settings.auto_update)
                        .on_toggle(Message::ToggleAutoUpdate)
                        .into(),
                ),
                divider(),
                setting_row(
                    "Ignore Alt shortcuts",
                    "Skip Alt-modified hotkeys in hardware keystroke fallback".to_string(),
                    muted,
                    toggler(self.settings.ignore_option_shortcuts)
                        .on_toggle(Message::ToggleIgnoreAlt)
                        .into(),
                ),
                divider(),
                setting_row(
                    "Show advanced decoders",
                    "Display Telex, VNI, Korean, and Japanese mode tabs in Drafts".to_string(),
                    muted,
                    toggler(self.settings.show_advanced)
                        .on_toggle(Message::ToggleShowAdvanced)
                        .into(),
                ),
            ]
            .spacing(10)
            .into(),
        );

        let appearance_card = section_card(
            dark,
            false,
            column![
                setting_row(
                    "Theme",
                    "Match Windows system theme or force Light / Dark".to_string(),
                    muted,
                    pick_list(
                        THEME_CHOICES,
                        Some(ThemeChoice(self.settings.theme)),
                        Message::SelectTheme
                    )
                    .width(Length::Fixed(180.0))
                    .into(),
                ),
                divider(),
                setting_row(
                    "Default Fallback Decoder",
                    "Decoder used when Drafts is set to Auto".to_string(),
                    muted,
                    pick_list(
                        DECODER_CHOICES,
                        Some(DecoderChoice(self.settings.fallback_decoder)),
                        Message::SelectDefaultDecoder
                    )
                    .width(Length::Fixed(180.0))
                    .into(),
                ),
            ]
            .spacing(10)
            .into(),
        );

        let danger_card = section_card(
            dark,
            true,
            setting_row(
                "Uninstall Draftback",
                "Remove app, shortcuts, Credential Manager key, and all local drafts".to_string(),
                muted,
                uninstall_ctrl,
            ),
        );

        scrollable(
            column![
                text("Storage & Retention").size(14).color(muted),
                storage_card,
                text("Windows Integration & Capture").size(14).color(muted),
                windows_card,
                text("Appearance & Decoder").size(14).color(muted),
                appearance_card,
                text("Danger Zone").size(14).color(Color::from_rgb8(239, 68, 68)),
                danger_card,
            ]
            .spacing(8)
            .padding(iced::Padding {
                top: 4.0,
                right: 14.0,
                bottom: 16.0,
                left: 4.0,
            })
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_about(&self, _dark: bool) -> Element<'_, Message> {
        let upd_text = if let Some(ref u) = self.update {
            if u.is_installing {
                format!(
                    "Installing update ({:.0}%): {}",
                    u.install_progress * 100.0,
                    u.install_stage.as_deref().unwrap_or("")
                )
            } else if u.is_checking {
                "Checking GitHub Releases...".to_string()
            } else if u.update_available {
                format!(
                    "Update available: v{} (current v{})",
                    u.latest_version.as_deref().unwrap_or("?"),
                    u.current_version
                )
            } else {
                format!("Up to date (v{})", u.current_version)
            }
        } else {
            format!("Draftback v{}", env!("CARGO_PKG_VERSION"))
        };

        let install_btn: Option<Element<'_, Message>> = self
            .update
            .as_ref()
            .filter(|u| u.update_available && !u.is_installing)
            .map(|_| {
                button(text("Install Update").size(12))
                    .padding([6, 12])
                    .on_press(Message::InstallUpdate)
                    .style(button::primary)
                    .into()
            });

        let mut upd_row = row![
            text(upd_text).size(13),
            horizontal_space(),
            button(text("Check for Updates").size(12))
                .padding([6, 12])
                .on_press(Message::CheckUpdate),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if let Some(btn) = install_btn {
            upd_row = upd_row.push(btn);
        }

        scrollable(
            column![
                row![
                    image(self.app_icon.clone()).width(48).height(48),
                    column![
                        text(format!("Draftback for Windows v{}", env!("CARGO_PKG_VERSION")))
                            .size(18),
                        text("Offline-first desktop draft recovery — 100% local, open-source MIT.")
                            .size(13),
                    ]
                    .spacing(4),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                upd_row,
                row![
                    button(text("GitHub Repo").size(12))
                        .padding([6, 12])
                        .on_press(Message::OpenRepo),
                    button(text("Report a Bug").size(12))
                        .padding([6, 12])
                        .on_press(Message::OpenBugReport),
                    button(text("Copy Diagnostics").size(12))
                        .padding([6, 12])
                        .on_press(Message::CopyDiagnostics),
                ]
                .spacing(10),
                text("Support Draftback").size(16),
                self.view_support_qr(),
            ]
            .spacing(14)
            .padding(8),
        )
        .height(Length::Fill)
        .into()
    }

    fn view_support_qr(&self) -> Element<'_, Message> {
        let is_vietqr = self.support_qr_method == SupportQrMethod::VietQr;

        let switch_row = row![
            button(text("VietQR (Vietnam)").size(12))
                .padding([6, 14])
                .on_press(Message::SelectSupportQr(SupportQrMethod::VietQr))
                .style(move |t, s| {
                    if is_vietqr {
                        button::primary(t, s)
                    } else {
                        button::secondary(t, s)
                    }
                }),
            button(text("PayPal QR").size(12))
                .padding([6, 14])
                .on_press(Message::SelectSupportQr(SupportQrMethod::PayPal))
                .style(move |t, s| {
                    if !is_vietqr {
                        button::primary(t, s)
                    } else {
                        button::secondary(t, s)
                    }
                }),
        ]
        .spacing(6);

        let qr_handle = if is_vietqr {
            self.vietqr_img.clone()
        } else {
            self.paypal_img.clone()
        };

        let qr_card = container(image(qr_handle).width(168).height(168))
            .padding(10)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::WHITE)),
                border: Border {
                    radius: 10.0.into(),
                    width: 1.0,
                    color: Color::from_rgba(0.5, 0.5, 0.5, 0.25),
                },
                ..Default::default()
            });

        let details: Element<'_, Message> = if is_vietqr {
            column![
                text("NGUYEN HONG SON").size(13),
                text("Techcombank · 1907 1652 4240 10")
                    .size(12)
                    .color(Color::from_rgb8(130, 130, 140)),
                button(text("Copy Account Number").size(12))
                    .padding([5, 12])
                    .on_press(Message::CopyBankAccount),
            ]
            .spacing(6)
            .align_x(Alignment::Center)
            .into()
        } else {
            column![
                text("PayPal · nsonnh").size(13),
                text("paypal.me/nsonnh")
                    .size(12)
                    .color(Color::from_rgb8(130, 130, 140)),
                button(text("Open PayPal.Me").size(12))
                    .padding([5, 12])
                    .on_press(Message::OpenPayPal),
            ]
            .spacing(6)
            .align_x(Alignment::Center)
            .into()
        };

        column![switch_row, qr_card, details]
            .spacing(10)
            .align_x(Alignment::Center)
            .into()
    }
}
