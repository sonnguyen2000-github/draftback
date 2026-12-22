use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use adw::prelude::*;
use draftback_core::{PruneStats, StorageSettings, ThemePreference};
use draftback_desktop_ipc::protocol::{
    DaemonStatusDto, DraftItemDto, IpcRequest, IpcResponse, OnboardingStateDto, StorageStatsDto,
};
use draftback_desktop_ipc::unix::{UnixIpcClient, default_socket_path};
use gtk4 as gtk;
use libadwaita as adw;

use draftback_linux_ui::{
    UiTab, apply_numeric_setting, decoder_from_index, decoder_index, format_bytes, format_time_hm,
    is_gnome_desktop, onboarding_back, onboarding_next, parse_tab_args, tab_after_onboarding,
    theme_from_index, theme_index, uninstall_package_command,
};

const DAEMON_AUTO_START_MAX_ATTEMPTS: u8 = 2;

thread_local! {
    static ACTIVE_UI: RefCell<Option<Weak<RefCell<UiState>>>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone)]
enum ReplyKind {
    Status,
    Onboarding,
    Stats,
    Drafts(String),
    SaveSettings,
    SetOpenAtLogin(bool),
    SetPaused,
    Quit,
    SetOnboardingStep(u8),
    CompleteOnboarding,
    DeleteDraft,
    Prune,
    ClearAll,
    Uninstall,
}

struct Job {
    request: IpcRequest,
    kind: ReplyKind,
}

struct Reply {
    kind: ReplyKind,
    result: Result<IpcResponse, String>,
}

#[derive(Clone)]
struct Backend {
    sender: Sender<Job>,
}

impl Backend {
    fn start() -> (Self, Receiver<Reply>) {
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let (reply_tx, reply_rx) = mpsc::channel::<Reply>();
        thread::Builder::new()
            .name("draftback-ui-ipc".to_string())
            .spawn(move || {
                let client = default_socket_path().map(UnixIpcClient::new);
                while let Ok(job) = job_rx.recv() {
                    let result = match &client {
                        Ok(client) => client.request(&job.request),
                        Err(error) => Err(error.clone()),
                    };
                    if reply_tx
                        .send(Reply {
                            kind: job.kind,
                            result,
                        })
                        .is_err()
                    {
                        break;
                    }
                    gtk::glib::MainContext::default().invoke(|| {
                        ACTIVE_UI.with(|active| {
                            if let Some(ui) = active.borrow().as_ref().and_then(Weak::upgrade) {
                                ui.borrow_mut().handle_replies();
                            }
                        });
                    });
                }
            })
            .expect("failed to start IPC worker thread");
        (Self { sender: job_tx }, reply_rx)
    }

    fn send(&self, kind: ReplyKind, request: IpcRequest) {
        if self.sender.send(Job { request, kind }).is_err() {
            eprintln!("Draftback UI IPC worker is unavailable");
        }
    }
}

struct UiState {
    backend: Backend,
    replies: Receiver<Reply>,
    window: adw::ApplicationWindow,
    header: adw::HeaderBar,
    root_stack: gtk::Stack,
    stack: gtk::Stack,
    banner: gtk::Label,
    banner_box: gtk::Box,
    retry_button: gtk::Button,
    toast_revealer: gtk::Revealer,
    toast_label: gtk::Label,
    toast_timeout: Rc<RefCell<Option<gtk::glib::SourceId>>>,
    pause_button: gtk::Button,
    search: gtk::SearchEntry,
    draft_list: gtk::ListBox,
    preview: gtk::TextView,
    preview_meta: gtk::Label,
    drafts: Vec<DraftItemDto>,
    selected_id: Option<i64>,
    settings: StorageSettings,
    stats_summary: gtk::Label,
    updating_controls: Rc<Cell<bool>>,
    ttl_entry: gtk::Entry,
    disk_entry: gtk::Entry,
    ram_entry: gtk::Entry,
    open_login_switch: gtk::Switch,
    advanced_switch: gtk::Switch,
    ignore_alt_switch: gtk::Switch,
    theme_dropdown: gtk::DropDown,
    decoder_dropdown: gtk::DropDown,
    onboarding_step: u8,
    onboarding_title: gtk::Label,
    onboarding_description: gtk::Label,
    onboarding_step_label: gtk::Label,
    onboarding_back: gtk::Button,
    onboarding_next: gtk::Button,
    onboarding_group: adw::PreferencesGroup,
    onboarding_autostart: gtk::Switch,
    initial_tab: UiTab,
    uninstall_child: Option<Child>,
    uninstall_cleanup_pending: bool,
    search_debounce: Rc<RefCell<Option<gtk::glib::SourceId>>>,
    daemon_auto_start_attempts: u8,
    daemon_start_in_progress: bool,
    last_revision: u64,
}

impl UiState {
    fn queue(&self, kind: ReplyKind, request: IpcRequest) {
        self.backend.send(kind, request);
    }

    fn refresh_all(&self) {
        self.queue(ReplyKind::Status, IpcRequest::Status);
        self.queue(ReplyKind::Onboarding, IpcRequest::GetOnboarding);
        self.queue(ReplyKind::Stats, IpcRequest::GetStats);
        self.refresh_drafts();
    }

    fn refresh_drafts(&self) {
        self.queue(
            ReplyKind::Drafts(self.search.text().to_string()),
            IpcRequest::ListDrafts {
                query: self.search.text().to_string(),
                mode: "auto".to_string(),
                // The IPC protocol caps responses at 1 MiB; small batches stay
                // usable even when individual snapshots approach the 64 KiB cap.
                limit: 12,
            },
        );
    }

    fn show_error(&self, error: impl AsRef<str>) {
        if self.root_stack.visible_child_name().as_deref() == Some("daemon-error") {
            return;
        }
        self.banner.set_text(error.as_ref());
        self.banner_box.set_visible(true);
        self.retry_button.set_visible(true);
    }

    fn show_daemon_unavailable(&self, error: &str) {
        if self.root_stack.visible_child_name().as_deref() == Some("daemon-error") {
            return;
        }
        eprintln!("Draftback daemon IPC unavailable: {error}");
        self.banner_box.set_visible(false);
        self.header.set_visible(false);
        self.root_stack.set_visible_child_name("daemon-error");
    }

    fn start_daemon_after_connection_error(&mut self, error: &str) {
        if self.daemon_start_in_progress
            || self.root_stack.visible_child_name().as_deref() == Some("daemon-error")
        {
            return;
        }
        if self.daemon_auto_start_attempts >= DAEMON_AUTO_START_MAX_ATTEMPTS {
            self.show_daemon_unavailable(error);
            return;
        }

        self.daemon_auto_start_attempts += 1;
        self.daemon_start_in_progress = true;
        self.banner.set_text("Starting Draftback…");
        self.banner_box.set_visible(true);
        self.retry_button.set_visible(false);
        let attempt = self.daemon_auto_start_attempts;
        start_daemon_in_background();
        schedule_daemon_auto_start_retry(attempt);
    }

    fn show_notice(&self, message: impl AsRef<str>) {
        self.toast_label.set_text(message.as_ref());
        self.toast_revealer.set_reveal_child(true);
        if let Some(source) = self.toast_timeout.borrow_mut().take() {
            source.remove();
        }
        let revealer = self.toast_revealer.clone();
        let timeout_slot = self.toast_timeout.clone();
        *self.toast_timeout.borrow_mut() = Some(gtk::glib::timeout_add_local_once(
            Duration::from_secs(3),
            move || {
                timeout_slot.borrow_mut().take();
                revealer.set_reveal_child(false);
            },
        ));
    }

    fn set_status(&self, status: DaemonStatusDto) {
        self.pause_button
            .set_label(if status.paused { "Resume" } else { "Pause" });
        if let Some(error) = status.store_error {
            eprintln!("Draftback encrypted vault unavailable: {error}");
            self.show_error(
                "The encrypted vault isn’t available. Check that your desktop keyring is unlocked, then retry.",
            );
        } else {
            self.banner_box.set_visible(false);
        }
    }

    fn set_stats(&mut self, stats: StorageStatsDto) {
        self.settings = stats.settings;
        self.updating_controls.set(true);
        self.ttl_entry
            .set_text(&self.settings.ttl_hours.to_string());
        self.disk_entry
            .set_text(&self.settings.max_disk_mb.to_string());
        self.ram_entry
            .set_text(&self.settings.max_ram_cache_mb.to_string());
        self.open_login_switch
            .set_active(self.settings.open_at_login);
        self.onboarding_autostart
            .set_active(self.settings.open_at_login);
        self.advanced_switch.set_active(self.settings.show_advanced);
        self.ignore_alt_switch
            .set_active(self.settings.ignore_option_shortcuts);
        self.theme_dropdown
            .set_selected(theme_index(self.settings.theme));
        self.decoder_dropdown
            .set_selected(decoder_index(self.settings.fallback_decoder));
        self.updating_controls.set(false);
        adw::StyleManager::default().set_color_scheme(color_scheme(self.settings.theme));
        self.stats_summary.set_text(&format!(
            "{} drafts · text {} · database {}",
            stats.draft_count,
            format_bytes(stats.total_text_bytes as u64),
            format_bytes(stats.db_file_bytes)
        ));
    }

    fn set_onboarding(&mut self, state: OnboardingStateDto) {
        self.onboarding_step = state.step.min(2);
        self.banner_box.set_visible(false);
        if state.completed {
            self.header.set_visible(true);
            self.root_stack.set_visible_child_name("main");
            self.stack
                .set_visible_child_name(tab_after_onboarding(self.initial_tab).as_str());
            return;
        }
        self.header.set_visible(false);
        self.root_stack.set_visible_child_name("onboarding");
        self.update_onboarding_view(None);
    }

    fn update_onboarding_view(&self, status: Option<&DaemonStatusDto>) {
        let (title, description) = match self.onboarding_step {
            0 => (
                "Welcome to Draftback",
                "Local-first, open-source draft recovery. Draft text stays on this device. Use Ctrl+Shift+D to open Draftback.".to_string(),
            ),
            1 => {
                let store_details = status
                    .and_then(|status| status.store_error.as_deref())
                    .map(|error| {
                        eprintln!("Draftback onboarding vault status: {error}");
                        "The encrypted vault is unavailable. Check that your desktop keyring is unlocked.".to_string()
                    })
                    .unwrap_or_else(|| {
                        status.map_or_else(
                            || "Checking the Secret Service and encrypted local vault…".to_string(),
                            |status| {
                                if status.store_ready {
                                    "Encrypted local vault is ready.".to_string()
                                } else {
                                    "The encrypted vault will initialize when setup finishes.".to_string()
                                }
                            },
                        )
                    });
                ("Encrypted Local Vault", store_details)
            }
            _ => (
                "Capture & Autostart",
                "Draftback uses AT-SPI snapshots with privacy checks and a passive keyboard fallback. Optionally start the tray when you sign in.".to_string(),
            ),
        };
        self.onboarding_title.set_text(title);
        self.onboarding_description.set_text(&description);
        self.onboarding_step_label
            .set_text(&format!("Step {} of 3", self.onboarding_step + 1));
        self.onboarding_back.set_sensitive(self.onboarding_step > 0);
        self.onboarding_next.set_label(if self.onboarding_step < 2 {
            "Continue"
        } else {
            "Finish Setup"
        });
        self.onboarding_group.set_visible(self.onboarding_step == 2);
    }

    fn set_drafts(&mut self, drafts: Vec<DraftItemDto>) {
        if self.drafts == drafts {
            return;
        }
        let was_updating_controls = self.updating_controls.replace(true);
        self.drafts = drafts;
        while let Some(row) = self.draft_list.row_at_index(0) {
            self.draft_list.remove(&row);
        }
        let now_ms = current_timestamp_ms();
        let previous_selected_id = self.selected_id;
        self.selected_id = None;
        for draft in &self.drafts {
            let first_line = draft.text.lines().next().unwrap_or("");
            let snippet: String = first_line.chars().take(90).collect();
            let time = format_time_hm(draft.updated_at_ms);
            let label = gtk::Label::new(Some(&format!(
                "{} · {} · {} · {}",
                draft.app_name,
                time,
                format_bytes(draft.text.len() as u64),
                snippet
            )));
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_tooltip_text(Some(&format!(
                "Updated {} ms ago",
                now_ms.saturating_sub(draft.updated_at_ms)
            )));
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&label));
            self.draft_list.append(&row);
            if Some(draft.id) == previous_selected_id && self.selected_id.is_none() {
                self.selected_id = Some(draft.id);
                self.draft_list.select_row(Some(&row));
            }
        }
        if self.selected_id.is_none() && !self.drafts.is_empty() {
            self.selected_id = Some(self.drafts[0].id);
            self.draft_list
                .select_row(self.draft_list.row_at_index(0).as_ref());
        }
        self.update_preview();
        self.updating_controls.set(was_updating_controls);
    }

    fn select_row(&mut self, row: Option<&gtk::ListBoxRow>) {
        self.selected_id = row
            .and_then(|row| usize::try_from(row.index()).ok())
            .and_then(|index| self.drafts.get(index))
            .map(|draft| draft.id);
        self.update_preview();
    }

    fn update_preview(&self) {
        if let Some(draft) = self
            .selected_id
            .and_then(|id| self.drafts.iter().find(|draft| draft.id == id))
        {
            let metadata = format!(
                "{} · {} · {}",
                draft.app_name,
                draft.bundle_id.as_deref().unwrap_or("unknown app"),
                draft.window_title.as_deref().unwrap_or("untitled window")
            );
            self.preview_meta.set_text(&metadata);
            self.preview.buffer().set_text(&draft.text);
        } else {
            self.preview_meta.set_text("Select a draft to preview");
            self.preview.buffer().set_text("");
        }
    }

    fn handle_replies(&mut self) {
        loop {
            let reply = match self.replies.try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return,
            };
            if matches!(&reply.kind, ReplyKind::Uninstall) {
                match reply.result {
                    Ok(response) if response.ok => self.finish_uninstall(false),
                    Ok(response) => {
                        let error = response
                            .error
                            .unwrap_or_else(|| "daemon rejected the uninstall request".to_string());
                        eprintln!("Draftback daemon uninstall request failed: {error}");
                        self.finish_uninstall(true);
                    }
                    Err(error) => {
                        eprintln!("Draftback daemon uninstall request failed: {error}");
                        self.finish_uninstall(true);
                    }
                }
                continue;
            }
            let response = match reply.result {
                Ok(response) if response.ok => response,
                Ok(response) => {
                    eprintln!(
                        "Draftback daemon rejected a request: {}",
                        response
                            .error
                            .unwrap_or_else(|| "unknown daemon error".to_string())
                    );
                    self.show_error("Draftback couldn’t complete that request. Please try again.");
                    continue;
                }
                Err(error) => {
                    self.start_daemon_after_connection_error(&error);
                    continue;
                }
            };
            self.daemon_auto_start_attempts = 0;
            self.daemon_start_in_progress = false;
            match reply.kind {
                ReplyKind::Status => match decode::<DaemonStatusDto>(response) {
                    Ok(status) => {
                        let revision_changed = status.revision != self.last_revision;
                        self.last_revision = status.revision;
                        let on_main =
                            self.root_stack.visible_child_name().as_deref() == Some("main");
                        self.set_status(status.clone());
                        self.update_onboarding_view(Some(&status));
                        if on_main
                            && revision_changed
                            && self.uninstall_child.is_none()
                            && !self.uninstall_cleanup_pending
                        {
                            self.refresh_drafts();
                            self.queue(ReplyKind::Stats, IpcRequest::GetStats);
                        }
                    }
                    Err(error) => {
                        eprintln!("Could not decode daemon status: {error}");
                        self.show_error("Couldn’t load Draftback status. Please retry.")
                    }
                },
                ReplyKind::Onboarding => match decode::<OnboardingStateDto>(response) {
                    Ok(state) => self.set_onboarding(state),
                    Err(error) => {
                        eprintln!("Could not decode onboarding state: {error}");
                        self.show_error("Couldn’t load setup status. Please retry.")
                    }
                },
                ReplyKind::Stats => match decode::<StorageStatsDto>(response) {
                    Ok(stats) => self.set_stats(stats),
                    Err(error) => {
                        eprintln!("Could not decode vault settings: {error}");
                        self.show_error("Couldn’t load settings. Please retry.")
                    }
                },
                ReplyKind::Drafts(query) => {
                    if self.search.text().as_str() == query {
                        match decode::<Vec<DraftItemDto>>(response) {
                            Ok(drafts) => self.set_drafts(drafts),
                            Err(error) => {
                                eprintln!("Could not decode drafts: {error}");
                                self.show_error("Couldn’t load drafts. Please retry.")
                            }
                        }
                    }
                }
                ReplyKind::SaveSettings => match decode::<StorageSettings>(response) {
                    Ok(settings) => {
                        self.settings = settings;
                        self.show_notice("Settings saved");
                    }
                    Err(error) => {
                        eprintln!("Could not decode saved settings: {error}");
                        self.show_error("Couldn’t save settings. Please retry.")
                    }
                },
                ReplyKind::SetOpenAtLogin(enabled) => {
                    self.settings.open_at_login = enabled;
                    self.updating_controls.set(true);
                    self.open_login_switch.set_active(enabled);
                    self.onboarding_autostart.set_active(enabled);
                    self.updating_controls.set(false);
                    self.show_notice(if enabled {
                        "Tray autostart enabled"
                    } else {
                        "Tray autostart disabled"
                    });
                }
                ReplyKind::SetPaused => {
                    self.queue(ReplyKind::Status, IpcRequest::Status);
                }
                ReplyKind::Quit => {}
                ReplyKind::SetOnboardingStep(step) => {
                    self.onboarding_step = step;
                    self.update_onboarding_view(None);
                    self.queue(ReplyKind::Status, IpcRequest::Status);
                }
                ReplyKind::CompleteOnboarding => {
                    self.header.set_visible(true);
                    self.root_stack.set_visible_child_name("main");
                    self.stack
                        .set_visible_child_name(tab_after_onboarding(self.initial_tab).as_str());
                    self.refresh_all();
                }
                ReplyKind::DeleteDraft => {
                    self.show_notice("Draft deleted");
                    self.selected_id = None;
                    self.refresh_drafts();
                    self.queue(ReplyKind::Stats, IpcRequest::GetStats);
                }
                ReplyKind::Prune => match decode::<PruneStats>(response) {
                    Ok(stats) => {
                        self.show_notice(&format!(
                            "Pruned {} expired and {} over-quota drafts",
                            stats.expired_deleted, stats.cap_deleted
                        ));
                        self.refresh_all();
                    }
                    Err(error) => {
                        eprintln!("Could not decode prune result: {error}");
                        self.show_error("Couldn’t prune drafts. Please retry.")
                    }
                },
                ReplyKind::ClearAll => {
                    self.show_notice("All drafts cleared");
                    self.selected_id = None;
                    self.refresh_all();
                }
                ReplyKind::Uninstall => unreachable!("uninstall replies are handled above"),
            }
        }
    }

    fn start_package_uninstall(&mut self) {
        // Remove the installed package before touching local data so cancelled authorization is safe.
        let pkexec = find_in_path("pkexec").is_some();
        let Some((program, args)) = uninstall_package_command(pkexec) else {
            self.show_uninstall_guidance(
                "pkexec is not installed. No local data was removed. Run `sudo apt purge draftback` to uninstall.",
            );
            return;
        };
        match Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => {
                self.uninstall_child = Some(child);
                schedule_uninstall_watch();
            }
            Err(error) => self.show_uninstall_guidance(&format!(
                "Could not start the package manager: {error}. No local data was removed. Run `sudo apt purge draftback` to uninstall."
            )),
        }
    }

    fn check_uninstall_package(&mut self) -> bool {
        let Some(mut child) = self.uninstall_child.take() else {
            return false;
        };
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    self.uninstall_cleanup_pending = true;
                    self.show_notice("Package removed; finishing cleanup…");
                    self.queue(ReplyKind::Uninstall, IpcRequest::UninstallApp);
                    schedule_uninstall_cleanup_timeout();
                } else {
                    self.show_uninstall_guidance(
                        "Uninstall cancelled — nothing was removed. Run `sudo apt purge draftback` if you want to uninstall from a terminal.",
                    );
                }
                false
            }
            Ok(None) => {
                self.uninstall_child = Some(child);
                true
            }
            Err(error) => {
                eprintln!("Could not check the package manager: {error}");
                self.show_uninstall_guidance(
                    "Could not check whether package removal completed. No local data was removed.",
                );
                false
            }
        }
    }

    fn finish_uninstall(&mut self, fallback_local_cleanup: bool) {
        if !self.uninstall_cleanup_pending {
            return;
        }
        self.uninstall_cleanup_pending = false;
        if fallback_local_cleanup {
            cleanup_user_data();
        }
        cleanup_user_service();
        stop_tray_process();
        spawn_detached_uninstall_cleanup();

        let window = self.window.clone();
        gtk::glib::timeout_add_local_once(Duration::from_millis(250), move || {
            remove_runtime_directory();
            gtk::glib::timeout_add_local_once(Duration::from_millis(250), move || {
                remove_runtime_directory();
                window.close();
            });
        });
    }

    fn show_uninstall_guidance(&self, message: &str) {
        let dialog = gtk::MessageDialog::builder()
            .transient_for(&self.window)
            .modal(true)
            .message_type(gtk::MessageType::Info)
            .buttons(gtk::ButtonsType::Ok)
            .text(message)
            .build();
        dialog.connect_response(move |dialog, _| {
            dialog.close();
        });
        dialog.present();
    }
}

fn schedule_uninstall_cleanup_timeout() {
    let weak = ACTIVE_UI.with(|active| active.borrow().clone());
    let Some(weak) = weak else {
        return;
    };
    gtk::glib::timeout_add_local_once(Duration::from_millis(900), move || {
        if let Some(ui) = weak.upgrade() {
            ui.borrow_mut().finish_uninstall(true);
        }
    });
}

fn schedule_uninstall_watch() {
    let weak = ACTIVE_UI.with(|active| active.borrow().clone());
    let Some(weak) = weak else {
        return;
    };
    gtk::glib::timeout_add_local(Duration::from_millis(100), move || {
        let Some(ui) = weak.upgrade() else {
            return gtk::glib::ControlFlow::Break;
        };
        if ui.borrow_mut().check_uninstall_package() {
            gtk::glib::ControlFlow::Continue
        } else {
            gtk::glib::ControlFlow::Break
        }
    });
}

pub fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let initial_tab = parse_tab_args(&args);
    let app = adw::Application::builder()
        .application_id("com.draftback.Draftback")
        .build();
    let inspector_restore = disable_gtk_inspector_keybinding();
    app.connect_shutdown(move |_| {
        if let Some((settings, previous)) = &inspector_restore {
            use gtk::gio::prelude::*;
            let _ = settings.set_boolean("enable-inspector-keybinding", *previous);
        }
    });
    let active_ui: Rc<RefCell<Option<Rc<RefCell<UiState>>>>> = Rc::new(RefCell::new(None));
    let active_ui_for_activate = Rc::clone(&active_ui);
    app.connect_activate(move |app| {
        if let Some(ui) = active_ui_for_activate.borrow().as_ref() {
            ui.borrow().window.present();
            return;
        }
        let (backend, replies) = Backend::start();
        let ui = build_ui(app, backend, replies, initial_tab);
        ACTIVE_UI.with(|active| *active.borrow_mut() = Some(Rc::downgrade(&ui)));
        ui.borrow().refresh_all();
        ui.borrow().window.present();
        *active_ui_for_activate.borrow_mut() = Some(Rc::clone(&ui));
    });
    let mut gtk_args = std::env::args();
    let program = gtk_args
        .next()
        .unwrap_or_else(|| "draftback-ui".to_string());
    app.run_with_args(&[program]);
}

fn build_ui(
    app: &adw::Application,
    backend: Backend,
    replies: Receiver<Reply>,
    initial_tab: UiTab,
) -> Rc<RefCell<UiState>> {
    let window = adw::ApplicationWindow::new(app);
    window.set_title(Some("Draftback"));
    window.set_default_size(900, 640);

    // Ctrl+Shift+D is Draftback's capture hotkey; prevent GTK's built-in
    // inspector shortcut from capturing it while the UI window is focused.
    let key_controller = gtk::EventControllerKey::new();
    key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    key_controller.connect_key_pressed(|_, key, _, state| {
        if key == gtk::gdk::Key::d
            && state.contains(gtk::gdk::ModifierType::CONTROL_MASK)
            && state.contains(gtk::gdk::ModifierType::SHIFT_MASK)
        {
            gtk::glib::Propagation::Stop
        } else {
            gtk::glib::Propagation::Proceed
        }
    });
    window.add_controller(key_controller);

    let root_stack = gtk::Stack::new();
    root_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    root_stack.set_vexpand(true);
    root_stack.set_hexpand(true);

    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_vexpand(true);
    stack.set_hexpand(true);

    let header = adw::HeaderBar::new();
    let switcher = gtk::StackSwitcher::new();
    switcher.set_stack(Some(&stack));
    header.set_title_widget(Some(&switcher));
    let pause_button = gtk::Button::with_label("Pause");
    let quit_button = gtk::Button::with_label("Quit");
    let menu_button = gtk::MenuButton::new();
    menu_button.set_icon_name("open-menu-symbolic");
    menu_button.set_tooltip_text(Some("Application menu"));
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 6);
    menu.set_margin_start(8);
    menu.set_margin_end(8);
    menu.set_margin_top(8);
    menu.set_margin_bottom(8);
    menu.append(&pause_button);
    menu.append(&quit_button);
    let popover = gtk::Popover::new();
    popover.set_child(Some(&menu));
    menu_button.set_popover(Some(&popover));
    header.pack_end(&menu_button);

    let banner_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    banner_box.add_css_class("card");
    banner_box.set_margin_start(12);
    banner_box.set_margin_end(12);
    banner_box.set_margin_top(8);
    banner_box.set_margin_bottom(8);
    banner_box.set_hexpand(true);
    let banner = gtk::Label::new(Some("Connecting to Draftback daemon…"));
    banner.set_xalign(0.0);
    banner.set_hexpand(true);
    banner.set_halign(gtk::Align::Fill);
    banner.set_wrap(true);
    banner.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    banner.set_natural_wrap_mode(gtk::NaturalWrapMode::Word);
    banner.set_max_width_chars(96);
    let retry_button = gtk::Button::with_label("Retry");
    retry_button.set_visible(false);
    retry_button.set_hexpand(false);
    let banner_icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
    banner_icon.add_css_class("warning");
    banner_box.append(&banner_icon);
    banner_box.append(&banner);
    banner_box.append(&retry_button);
    banner_box.set_visible(false);

    let toast_label = gtk::Label::new(None);
    toast_label.set_margin_start(14);
    toast_label.set_margin_end(14);
    toast_label.set_margin_top(8);
    toast_label.set_margin_bottom(8);
    let toast_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    toast_box.add_css_class("osd");
    toast_box.set_halign(gtk::Align::Center);
    toast_box.append(&toast_label);
    let toast_revealer = gtk::Revealer::new();
    toast_revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    toast_revealer.set_transition_duration(180);
    toast_revealer.set_halign(gtk::Align::Center);
    toast_revealer.set_valign(gtk::Align::Start);
    toast_revealer.set_margin_top(12);
    toast_revealer.set_child(Some(&toast_box));
    let toast_timeout = Rc::new(RefCell::new(None));

    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search drafts…"));
    let refresh_button = gtk::Button::with_label("Refresh");
    let search_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    search_row.append(&search);
    search.set_hexpand(true);
    search_row.append(&refresh_button);
    let drafts_heading = gtk::Label::new(Some("Recent drafts (up to 12 results)"));
    drafts_heading.set_xalign(0.0);

    let draft_list = gtk::ListBox::new();
    draft_list.set_selection_mode(gtk::SelectionMode::Single);
    draft_list.add_css_class("boxed-list");
    let list_scroll = gtk::ScrolledWindow::new();
    list_scroll.set_min_content_width(300);
    list_scroll.set_child(Some(&draft_list));
    list_scroll.set_vexpand(true);
    let preview_meta = gtk::Label::new(Some("Select a draft to preview"));
    preview_meta.set_xalign(0.0);
    preview_meta.set_wrap(true);
    preview_meta.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    preview_meta.set_natural_wrap_mode(gtk::NaturalWrapMode::Word);
    preview_meta.set_max_width_chars(72);
    let preview = gtk::TextView::new();
    preview.set_editable(false);
    preview.set_monospace(false);
    preview.set_wrap_mode(gtk::WrapMode::WordChar);
    let preview_scroll = gtk::ScrolledWindow::new();
    preview_scroll.set_child(Some(&preview));
    preview_scroll.set_vexpand(true);
    let copy_button = gtk::Button::with_label("Copy");
    let delete_button = gtk::Button::with_label("Delete");
    let draft_actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    draft_actions.append(&copy_button);
    draft_actions.append(&delete_button);
    let preview_column = gtk::Box::new(gtk::Orientation::Vertical, 8);
    preview_column.append(&preview_meta);
    preview_column.append(&preview_scroll);
    preview_column.append(&draft_actions);
    let split = gtk::Paned::new(gtk::Orientation::Horizontal);
    split.set_start_child(Some(&list_scroll));
    split.set_end_child(Some(&preview_column));
    split.set_position(330);
    split.set_vexpand(true);
    let drafts_page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    drafts_page.set_margin_start(12);
    drafts_page.set_margin_end(12);
    drafts_page.set_margin_top(12);
    drafts_page.set_margin_bottom(12);
    drafts_page.append(&drafts_heading);
    drafts_page.append(&search_row);
    drafts_page.append(&split);
    stack.add_titled(&drafts_page, Some("drafts"), "Drafts");

    let ttl_entry = numeric_entry("48");
    let disk_entry = numeric_entry("50");
    let ram_entry = numeric_entry("16");
    let (open_login_row, open_login_switch) = switch_row(
        "Start tray at login",
        "Create an XDG autostart entry for the Draftback tray",
    );
    let (advanced_row, advanced_switch) = switch_row(
        "Show advanced decoders",
        "Enable language decoder options in the draft history",
    );
    let (ignore_alt_row, ignore_alt_switch) = switch_row(
        "Ignore Alt-modified shortcuts",
        "Skip Alt shortcuts in the hardware keyboard fallback",
    );
    let settings_group = adw::PreferencesGroup::new();
    settings_group.set_title("Storage and capture");
    settings_group.add(&settings_row("Retention (hours)", &ttl_entry));
    settings_group.add(&settings_row("Maximum database (MB)", &disk_entry));
    settings_group.add(&settings_row("RAM cache (MB)", &ram_entry));
    settings_group.add(&open_login_row);
    settings_group.add(&advanced_row);
    settings_group.add(&ignore_alt_row);
    let theme_dropdown = gtk::DropDown::from_strings(&["System", "Dark", "Light"]);
    let decoder_dropdown = gtk::DropDown::from_strings(&[
        "Auto",
        "Raw",
        "Vietnamese (Telex)",
        "Vietnamese (VNI)",
        "Korean (2-set)",
        "Japanese (Romaji)",
    ]);
    settings_group.add(&settings_row("Theme", &theme_dropdown));
    settings_group.add(&settings_row("Default fallback decoder", &decoder_dropdown));
    let settings_refresh = gtk::Button::with_label("Refresh settings");
    let stats_summary = gtk::Label::new(Some("Storage statistics unavailable"));
    stats_summary.set_xalign(0.0);
    let prune_button = gtk::Button::with_label("Prune expired / over-quota drafts");
    let clear_all_button = gtk::Button::with_label("Clear all drafts");
    let remove_data_button = gtk::Button::with_label("Uninstall Draftback");
    remove_data_button.add_css_class("destructive-action");
    let settings_column = gtk::Box::new(gtk::Orientation::Vertical, 12);
    settings_column.set_margin_start(12);
    settings_column.set_margin_end(12);
    settings_column.set_margin_top(12);
    settings_column.set_margin_bottom(12);
    settings_column.append(&settings_group);
    settings_column.append(&stats_summary);
    settings_column.append(&settings_refresh);
    settings_column.append(&prune_button);
    settings_column.append(&clear_all_button);
    let danger_group = adw::PreferencesGroup::new();
    danger_group.set_title("Danger Zone");
    danger_group.set_description(Some(
        "Remove the installed app, daemon service, autostart entry, keychain key, and all saved drafts.",
    ));
    danger_group.add(&settings_row("Uninstall Draftback", &remove_data_button));
    settings_column.append(&danger_group);
    let settings_scroll = gtk::ScrolledWindow::new();
    settings_scroll.set_child(Some(&settings_column));
    stack.add_titled(&settings_scroll, Some("settings"), "Settings");

    let about_title = gtk::Label::new(Some(&format!("Draftback v{}", env!("CARGO_PKG_VERSION"))));
    about_title.add_css_class("title-1");
    let about_description = gtk::Label::new(Some(
        "Offline-first desktop draft recovery. Your drafts stay on this device.",
    ));
    about_description.set_wrap(true);
    let repo_link = gtk::LinkButton::with_label(
        "https://github.com/sonnguyen2000-github/draftback",
        "GitHub project & support",
    );
    let about_page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    about_page.set_halign(gtk::Align::Center);
    about_page.set_valign(gtk::Align::Center);
    about_page.append(&about_title);
    about_page.append(&about_description);
    about_page.append(&repo_link);
    stack.add_titled(&about_page, Some("about"), "About");

    let onboarding_title = gtk::Label::new(Some("Welcome to Draftback"));
    onboarding_title.add_css_class("title-1");
    let onboarding_description = gtk::Label::new(Some("Local-first draft recovery."));
    onboarding_description.set_wrap(true);
    onboarding_description.set_max_width_chars(72);
    let onboarding_step_label = gtk::Label::new(Some("Step 1 of 3"));
    let onboarding_back = gtk::Button::with_label("Back");
    let onboarding_next = gtk::Button::with_label("Continue");
    let (onboarding_autostart_row, onboarding_autostart) = switch_row(
        "Start tray at login",
        "Optional; can be changed later in Settings",
    );
    let onboarding_group = adw::PreferencesGroup::new();
    onboarding_group.set_visible(false);
    onboarding_group.add(&onboarding_autostart_row);
    let onboarding_nav = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    onboarding_nav.append(&onboarding_back);
    onboarding_nav.append(&onboarding_step_label);
    onboarding_step_label.set_hexpand(true);
    onboarding_step_label.set_halign(gtk::Align::Center);
    onboarding_nav.append(&onboarding_next);
    let onboarding_page = gtk::Box::new(gtk::Orientation::Vertical, 20);
    onboarding_page.set_margin_start(36);
    onboarding_page.set_margin_end(36);
    onboarding_page.set_margin_top(40);
    onboarding_page.set_margin_bottom(40);
    onboarding_page.set_valign(gtk::Align::Center);
    onboarding_page.append(&onboarding_title);
    onboarding_page.append(&onboarding_description);
    onboarding_page.append(&onboarding_group);
    onboarding_page.append(&onboarding_nav);
    let main_overlay = gtk::Overlay::new();
    main_overlay.set_child(Some(&stack));
    main_overlay.add_overlay(&toast_revealer);
    root_stack.add_named(&main_overlay, Some("main"));
    root_stack.add_named(&onboarding_page, Some("onboarding"));
    let daemon_error_icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
    daemon_error_icon.add_css_class("warning");
    daemon_error_icon.set_pixel_size(48);
    let daemon_error_title = gtk::Label::new(Some("Draftback couldn’t start"));
    daemon_error_title.add_css_class("title-2");
    let daemon_error_description = gtk::Label::new(Some(
        "Try again. If the problem persists, reinstall Draftback or check that its background service is available.",
    ));
    daemon_error_description.set_wrap(true);
    daemon_error_description.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    daemon_error_description.set_max_width_chars(72);
    daemon_error_description.set_justify(gtk::Justification::Center);
    let daemon_retry_button = gtk::Button::with_label("Retry");
    daemon_retry_button.add_css_class("suggested-action");
    let daemon_error_page = gtk::Box::new(gtk::Orientation::Vertical, 16);
    daemon_error_page.add_css_class("card");
    daemon_error_page.set_halign(gtk::Align::Center);
    daemon_error_page.set_valign(gtk::Align::Center);
    daemon_error_page.set_margin_start(36);
    daemon_error_page.set_margin_end(36);
    daemon_error_page.set_margin_top(32);
    daemon_error_page.set_margin_bottom(32);
    daemon_error_page.append(&daemon_error_icon);
    daemon_error_page.append(&daemon_error_title);
    daemon_error_page.append(&daemon_error_description);
    daemon_error_page.append(&daemon_retry_button);
    root_stack.add_named(&daemon_error_page, Some("daemon-error"));
    root_stack.set_visible_child_name("onboarding");
    header.set_visible(false);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&header);
    root.append(&banner_box);
    root.append(&root_stack);
    window.set_content(Some(&root));

    let (backend, replies) = (backend, replies);
    let state = Rc::new(RefCell::new(UiState {
        backend,
        replies,
        window,
        header,
        root_stack,
        stack,
        banner,
        banner_box,
        retry_button: retry_button.clone(),
        toast_revealer,
        toast_label,
        toast_timeout,
        pause_button,
        search,
        draft_list,
        preview,
        preview_meta,
        drafts: Vec::new(),
        selected_id: None,
        settings: StorageSettings::default(),
        stats_summary,
        updating_controls: Rc::new(Cell::new(false)),
        ttl_entry,
        disk_entry,
        ram_entry,
        open_login_switch,
        advanced_switch,
        ignore_alt_switch,
        theme_dropdown,
        decoder_dropdown,
        onboarding_step: 0,
        onboarding_title,
        onboarding_description,
        onboarding_step_label,
        onboarding_back,
        onboarding_next,
        onboarding_group,
        onboarding_autostart,
        initial_tab,
        uninstall_child: None,
        uninstall_cleanup_pending: false,
        search_debounce: Rc::new(RefCell::new(None)),
        daemon_auto_start_attempts: 0,
        daemon_start_in_progress: false,
        last_revision: 0,
    }));

    state.borrow().update_onboarding_view(None);
    schedule_live_refresh(&state);
    connect_signals(
        &state,
        retry_button,
        daemon_retry_button,
        refresh_button,
        copy_button,
        delete_button,
        quit_button,
        settings_refresh,
        prune_button,
        clear_all_button,
        remove_data_button,
    );
    state
}

fn connect_signals(
    state: &Rc<RefCell<UiState>>,
    retry_button: gtk::Button,
    daemon_retry_button: gtk::Button,
    refresh_button: gtk::Button,
    copy_button: gtk::Button,
    delete_button: gtk::Button,
    quit_button: gtk::Button,
    settings_refresh: gtk::Button,
    prune_button: gtk::Button,
    clear_all_button: gtk::Button,
    remove_data_button: gtk::Button,
) {
    let weak = Rc::downgrade(state);
    retry_button.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            state.borrow().banner_box.set_visible(false);
            state.borrow().refresh_all();
        }
    });
    let weak = Rc::downgrade(state);
    daemon_retry_button.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            let mut state = state.borrow_mut();
            state.daemon_auto_start_attempts = 0;
            state.daemon_start_in_progress = false;
            state.header.set_visible(false);
            state.root_stack.set_visible_child_name("onboarding");
            state.banner_box.set_visible(false);
            state.start_daemon_after_connection_error("manual retry");
        }
    });
    let weak = Rc::downgrade(state);
    refresh_button.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            state.borrow().refresh_drafts();
        }
    });
    let weak = Rc::downgrade(state);
    settings_refresh.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            state.borrow().queue(ReplyKind::Stats, IpcRequest::GetStats);
        }
    });
    let weak = Rc::downgrade(state);
    prune_button.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            state.borrow().queue(ReplyKind::Prune, IpcRequest::PruneNow);
        }
    });
    connect_confirmation(
        state,
        clear_all_button,
        "Clear every saved draft?",
        ReplyKind::ClearAll,
        IpcRequest::ClearAll,
    );
    connect_uninstall_confirmation(state, remove_data_button);
    let weak = Rc::downgrade(state);
    quit_button.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            state.borrow().queue(ReplyKind::Quit, IpcRequest::Quit);
            state.borrow().window.close();
        }
    });
    let weak = Rc::downgrade(state);
    state.borrow().pause_button.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            let paused = state.borrow().pause_button.label().as_deref() == Some("Pause");
            state
                .borrow()
                .queue(ReplyKind::SetPaused, IpcRequest::SetPaused { paused });
        }
    });
    let weak = Rc::downgrade(state);
    let search_debounce = state.borrow().search_debounce.clone();
    state.borrow().search.connect_search_changed(move |_| {
        if let Some(state) = weak.upgrade() {
            if let Some(source) = search_debounce.borrow_mut().take() {
                source.remove();
            }
            let weak_state = Rc::downgrade(&state);
            let debounce_slot = search_debounce.clone();
            *search_debounce.borrow_mut() = Some(gtk::glib::timeout_add_local_once(
                Duration::from_millis(180),
                move || {
                    debounce_slot.borrow_mut().take();
                    if let Some(state) = weak_state.upgrade() {
                        state.borrow().refresh_drafts();
                    }
                },
            ));
        }
    });
    let weak = Rc::downgrade(state);
    let updating_controls = state.borrow().updating_controls.clone();
    state
        .borrow()
        .draft_list
        .connect_row_selected(move |_, row| {
            if updating_controls.get() {
                return;
            }
            if let Some(state) = weak.upgrade() {
                state.borrow_mut().select_row(row);
            }
        });
    let weak = Rc::downgrade(state);
    copy_button.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            let state = state.borrow();
            if let Some(draft) = state
                .selected_id
                .and_then(|id| state.drafts.iter().find(|draft| draft.id == id))
            {
                if let Some(display) = gtk::gdk::Display::default() {
                    display.clipboard().set_text(&draft.text);
                    state.show_notice("Draft copied to clipboard");
                } else {
                    state.show_error("The desktop clipboard is unavailable");
                }
            }
        }
    });
    let weak = Rc::downgrade(state);
    delete_button.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            let borrowed = state.borrow();
            let Some(id) = borrowed.selected_id else {
                return;
            };
            let dialog = gtk::MessageDialog::builder()
                .transient_for(&borrowed.window)
                .modal(true)
                .message_type(gtk::MessageType::Warning)
                .buttons(gtk::ButtonsType::Cancel)
                .text("Delete this saved draft?")
                .build();
            dialog.add_button("Delete", gtk::ResponseType::Accept);
            drop(borrowed);
            let weak_state = weak.clone();
            dialog.connect_response(move |dialog, response| {
                if response == gtk::ResponseType::Accept
                    && let Some(state) = weak_state.upgrade()
                {
                    state
                        .borrow()
                        .queue(ReplyKind::DeleteDraft, IpcRequest::DeleteDraft { id });
                }
                dialog.close();
            });
            dialog.present();
        }
    });

    connect_numeric_setting(state, "ttl_hours");
    connect_numeric_setting(state, "max_disk_mb");
    connect_numeric_setting(state, "max_ram_cache_mb");
    connect_switch(state, "open_at_login");
    connect_switch(state, "advanced");
    connect_switch(state, "ignore_alt");
    connect_dropdowns(state);
    connect_onboarding(state);
}

fn connect_uninstall_confirmation(state: &Rc<RefCell<UiState>>, button: gtk::Button) {
    let weak = Rc::downgrade(state);
    button.connect_clicked(move |_| {
        let Some(state) = weak.upgrade() else {
            return;
        };
        let borrowed = state.borrow();
        let dialog = gtk::MessageDialog::builder()
            .transient_for(&borrowed.window)
            .modal(true)
            .message_type(gtk::MessageType::Warning)
            .buttons(gtk::ButtonsType::Cancel)
            .text("Uninstall Draftback?")
            .secondary_text(
                "This removes the installed package, stops and disables the user daemon service, removes autostart, the keychain key, and all drafts. Administrator authorization may be requested.",
            )
            .build();
        dialog.add_button("Uninstall", gtk::ResponseType::Accept);
        drop(borrowed);
        let weak_state = weak.clone();
        dialog.connect_response(move |dialog, response| {
            if response == gtk::ResponseType::Accept
                && let Some(state) = weak_state.upgrade()
            {
                state.borrow_mut().start_package_uninstall();
            }
            dialog.close();
        });
        dialog.present();
    });
}

fn connect_confirmation(
    state: &Rc<RefCell<UiState>>,
    button: gtk::Button,
    message: &'static str,
    kind: ReplyKind,
    request: IpcRequest,
) {
    let weak = Rc::downgrade(state);
    button.connect_clicked(move |_| {
        let Some(state) = weak.upgrade() else {
            return;
        };
        let borrowed = state.borrow();
        let dialog = gtk::MessageDialog::builder()
            .transient_for(&borrowed.window)
            .modal(true)
            .message_type(gtk::MessageType::Warning)
            .buttons(gtk::ButtonsType::Cancel)
            .text(message)
            .build();
        dialog.add_button("Confirm", gtk::ResponseType::Accept);
        drop(borrowed);
        let weak_state = weak.clone();
        let kind = kind.clone();
        let request = request.clone();
        dialog.connect_response(move |dialog, response| {
            if response == gtk::ResponseType::Accept
                && let Some(state) = weak_state.upgrade()
            {
                state.borrow().queue(kind.clone(), request.clone());
            }
            dialog.close();
        });
        dialog.present();
    });
}
fn connect_numeric_setting(state: &Rc<RefCell<UiState>>, field: &'static str) {
    let entry = {
        let state = state.borrow();
        match field {
            "ttl_hours" => state.ttl_entry.clone(),
            "max_disk_mb" => state.disk_entry.clone(),
            _ => state.ram_entry.clone(),
        }
    };
    let weak = Rc::downgrade(state);
    entry.connect_activate(move |entry| save_numeric_setting(&weak, field, entry));

    let focus = gtk::EventControllerFocus::new();
    let weak = Rc::downgrade(state);
    focus.connect_leave(move |focus| {
        let Some(entry) = focus.widget().and_downcast::<gtk::Entry>() else {
            return;
        };
        save_numeric_setting(&weak, field, &entry);
    });
    entry.add_controller(focus);
}

fn save_numeric_setting(
    weak: &std::rc::Weak<RefCell<UiState>>,
    field: &'static str,
    entry: &gtk::Entry,
) {
    if let Some(state) = weak.upgrade() {
        let mut state = state.borrow_mut();
        let previous = state.settings;
        let mut settings = previous;
        if apply_numeric_setting(&mut settings, field, entry.text().as_str()) {
            if settings == previous {
                return;
            }
            state.settings = settings;
            state.queue(
                ReplyKind::SaveSettings,
                IpcRequest::UpdateSettings { settings },
            );
        } else {
            state.show_notice("Enter a valid whole-number value");
        }
    }
}

fn connect_switch(state: &Rc<RefCell<UiState>>, which: &'static str) {
    let switch = {
        let state = state.borrow();
        match which {
            "open_at_login" => state.open_login_switch.clone(),
            "advanced" => state.advanced_switch.clone(),
            _ => state.ignore_alt_switch.clone(),
        }
    };
    let weak = Rc::downgrade(state);
    let updating_controls = state.borrow().updating_controls.clone();
    switch.connect_notify_local(Some("active"), move |switch, _| {
        if updating_controls.get() {
            return;
        }
        if let Some(state) = weak.upgrade() {
            let mut state = state.borrow_mut();
            let enabled = switch.is_active();
            if which == "open_at_login" {
                state.queue(
                    ReplyKind::SetOpenAtLogin(enabled),
                    IpcRequest::SetOpenAtLogin { enabled },
                );
            } else {
                if which == "advanced" {
                    state.settings.show_advanced = enabled;
                } else {
                    state.settings.ignore_option_shortcuts = enabled;
                }
                let settings = state.settings;
                state.queue(
                    ReplyKind::SaveSettings,
                    IpcRequest::UpdateSettings { settings },
                );
            }
        }
    });
}

fn connect_dropdowns(state: &Rc<RefCell<UiState>>) {
    let (theme, decoder) = {
        let state = state.borrow();
        (state.theme_dropdown.clone(), state.decoder_dropdown.clone())
    };
    let updating_controls = state.borrow().updating_controls.clone();
    let weak = Rc::downgrade(state);
    theme.connect_selected_notify(move |dropdown| {
        if updating_controls.get() {
            return;
        }
        if let Some(state) = weak.upgrade() {
            let mut state = state.borrow_mut();
            state.settings.theme = theme_from_index(dropdown.selected());
            adw::StyleManager::default().set_color_scheme(color_scheme(state.settings.theme));
            let settings = state.settings;
            state.queue(
                ReplyKind::SaveSettings,
                IpcRequest::UpdateSettings { settings },
            );
        }
    });
    let updating_controls = state.borrow().updating_controls.clone();
    let weak = Rc::downgrade(state);
    decoder.connect_selected_notify(move |dropdown| {
        if updating_controls.get() {
            return;
        }
        if let Some(state) = weak.upgrade() {
            let mut state = state.borrow_mut();
            state.settings.fallback_decoder = decoder_from_index(dropdown.selected());
            let settings = state.settings;
            state.queue(
                ReplyKind::SaveSettings,
                IpcRequest::UpdateSettings { settings },
            );
        }
    });
}

fn connect_onboarding(state: &Rc<RefCell<UiState>>) {
    let weak = Rc::downgrade(state);
    state.borrow().onboarding_back.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            let state = state.borrow_mut();
            let step = onboarding_back(state.onboarding_step);
            state.queue(
                ReplyKind::SetOnboardingStep(step),
                IpcRequest::SetOnboardingStep { step },
            );
        }
    });
    let weak = Rc::downgrade(state);
    state.borrow().onboarding_next.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            let state = state.borrow_mut();
            if state.onboarding_step < 2 {
                let step = onboarding_next(state.onboarding_step);
                state.queue(
                    ReplyKind::SetOnboardingStep(step),
                    IpcRequest::SetOnboardingStep { step },
                );
            } else {
                state.queue(
                    ReplyKind::CompleteOnboarding,
                    IpcRequest::CompleteOnboarding,
                );
            }
        }
    });
    let weak = Rc::downgrade(state);
    let updating_controls = state.borrow().updating_controls.clone();
    state
        .borrow()
        .onboarding_autostart
        .connect_notify_local(Some("active"), move |switch, _| {
            if updating_controls.get() {
                return;
            }
            if let Some(state) = weak.upgrade() {
                let state = state.borrow();
                let enabled = switch.is_active();
                state.queue(
                    ReplyKind::SetOpenAtLogin(enabled),
                    IpcRequest::SetOpenAtLogin { enabled },
                );
            }
        });
}

fn numeric_entry(default: &str) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_text(default);
    entry.set_input_purpose(gtk::InputPurpose::Digits);
    entry.set_width_chars(8);
    gtk::prelude::EntryExt::set_alignment(&entry, 1.0);
    entry
}

fn switch_row(title: &str, subtitle: &str) -> (adw::ActionRow, gtk::Switch) {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    row.set_activatable(false);
    row.add_suffix(&switch);
    (row, switch)
}

fn settings_row<W: IsA<gtk::Widget>>(title: &str, suffix: &W) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).build();
    row.add_suffix(suffix);
    row
}

fn color_scheme(theme: ThemePreference) -> adw::ColorScheme {
    match theme {
        ThemePreference::System => adw::ColorScheme::Default,
        ThemePreference::Dark => adw::ColorScheme::ForceDark,
        ThemePreference::Light => adw::ColorScheme::ForceLight,
    }
}

fn decode<T: serde::de::DeserializeOwned>(response: IpcResponse) -> Result<T, String> {
    let data = response
        .data
        .ok_or_else(|| "daemon returned no IPC payload".to_string())?;
    serde_json::from_value(data).map_err(|error| format!("invalid daemon response: {error}"))
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn find_in_path(program: &str) -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|directory| {
        let path = directory.join(program);
        path.is_file().then_some(path)
    })
}

fn disable_gtk_inspector_keybinding() -> Option<(gtk::gio::Settings, bool)> {
    use gtk::gio::prelude::*;
    let source = gtk::gio::SettingsSchemaSource::default()?;
    let schema = source.lookup("org.gtk.gtk4.Settings.Debug", true)?;
    let settings = gtk::gio::Settings::new_full(&schema, None::<&gtk::gio::SettingsBackend>, None);
    let previous = settings.boolean("enable-inspector-keybinding");
    if previous {
        let _ = settings.set_boolean("enable-inspector-keybinding", false);
    }
    Some((settings, previous))
}

fn schedule_live_refresh(ui: &Rc<RefCell<UiState>>) {
    let weak = Rc::downgrade(ui);
    gtk::glib::timeout_add_local(Duration::from_millis(1_000), move || {
        let Some(ui) = weak.upgrade() else {
            return gtk::glib::ControlFlow::Break;
        };
        let state = ui.borrow();
        if state.daemon_start_in_progress
            || state.uninstall_child.is_some()
            || state.uninstall_cleanup_pending
        {
            return gtk::glib::ControlFlow::Continue;
        }
        match state.root_stack.visible_child_name().as_deref() {
            Some("main") | Some("onboarding") => {
                state.queue(ReplyKind::Status, IpcRequest::Status);
            }
            _ => {}
        }
        gtk::glib::ControlFlow::Continue
    });
}

fn schedule_daemon_auto_start_retry(attempt: u8) {
    let weak = ACTIVE_UI.with(|active| active.borrow().clone());
    let Some(weak) = weak else {
        return;
    };
    let delay = match attempt {
        1 => Duration::from_millis(700),
        _ => Duration::from_millis(1_500),
    };
    gtk::glib::timeout_add_local_once(delay, move || {
        if let Some(ui) = weak.upgrade() {
            let mut ui = ui.borrow_mut();
            ui.daemon_start_in_progress = false;
            ui.refresh_all();
        }
    });
}

fn start_daemon_in_background() {
    let _ = thread::Builder::new()
        .name("draftback-daemon-autostart".to_string())
        .spawn(|| {
            let systemctl_started = Command::new("systemctl")
                .args(["--user", "enable", "--now", "draftback-daemon.service"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok();

            if !systemctl_started {
                if let Some(daemon) = daemon_binary_path() {
                    let _ = Command::new(daemon)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn();
                }
            }

            let current_desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
            let session_desktop = std::env::var("XDG_SESSION_DESKTOP").ok();
            if is_gnome_desktop(current_desktop.as_deref(), session_desktop.as_deref()) {
                let _ = Command::new("gsettings")
                    .args([
                        "set",
                        "org.gnome.desktop.interface",
                        "toolkit-accessibility",
                        "true",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        });
}

fn daemon_binary_path() -> Option<PathBuf> {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|executable| {
            executable
                .parent()
                .map(|directory| directory.join("draftback-daemon"))
        })
        .filter(|path| path.is_file());
    sibling.or_else(|| find_in_path("draftback-daemon"))
}

fn cleanup_user_data() {
    let _ = draftback_core::delete_default_keychain_key();
    if let Ok(data_dir) = draftback_core::default_data_dir() {
        let _ = std::fs::remove_dir_all(data_dir);
    }
    if let Some(config_home) = config_home() {
        let _ = std::fs::remove_file(config_home.join("autostart/draftback-tray.desktop"));
        remove_matching_service_files(&config_home.join("systemd/user"));
    }
}

fn cleanup_user_service() {
    // Do not stop the daemon synchronously here: it is already exiting cleanly
    // after UninstallApp and needs to finish removing its runtime socket/lock.
    // A detached cleanup pass runs a moment later to remove whatever remains.
    if let Some(config_home) = config_home() {
        remove_matching_service_files(&config_home.join("systemd/user"));
    }
    if find_in_path("systemctl").is_some() {
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn spawn_detached_uninstall_cleanup() {
    let script = r#"
(sleep 1
systemctl --user disable draftback-daemon.service >/dev/null 2>&1 || true
systemctl --user disable --now draftback-daemon.service >/dev/null 2>&1 || true
systemctl --user daemon-reload >/dev/null 2>&1 || true
pkill -x draftback-tray >/dev/null 2>&1 || true
if [ -n "$XDG_RUNTIME_DIR" ]; then rm -rf -- "$XDG_RUNTIME_DIR/draftback"; fi
if [ -n "$HOME" ]; then
    find "$HOME/.config/systemd/user" -maxdepth 4 -name 'draftback-daemon.service' -delete 2>/dev/null || true
    rmdir "$HOME/.config/systemd/user/default.target.wants" 2>/dev/null || true
    rmdir "$HOME/.config/systemd/user" 2>/dev/null || true
fi) >/dev/null 2>&1 &
"#;
    match Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => {}
        Err(error) => eprintln!("failed to start detached uninstall cleanup: {error}"),
    }
}

fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })
}

fn remove_matching_service_files(path: &Path) {
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let entry_path = entry.path();
        if entry.file_name() == "draftback-daemon.service" {
            let _ = std::fs::remove_file(entry_path);
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_matching_service_files(&entry_path);
        }
    }
}

fn stop_tray_process() {
    if find_in_path("pkill").is_some() {
        let _ = Command::new("pkill")
            .args(["-x", "draftback-tray"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn remove_runtime_directory() {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|path| !path.is_empty()) {
        let _ = std::fs::remove_dir_all(PathBuf::from(runtime_dir).join("draftback"));
    }
}
