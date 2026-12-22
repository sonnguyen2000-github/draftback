//! AT-SPI focus listener and privacy-gated focused-text reader.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use atspi::Role;
use atspi::connection::AccessibilityConnection;
use atspi::events::object::StateChangedEvent;
use atspi::proxy::accessible::AccessibleProxy;
use atspi::proxy::text::TextProxy;
use atspi::proxy::value::ValueProxy;
use atspi::{Interface, State};
use draftback_core::{AppContext, DEFAULT_MAX_SNAPSHOT_BYTES, PrivacyConfig};
use futures_lite::StreamExt;
use tokio::sync::mpsc as async_mpsc;
use zbus::fdo::DBusProxy;

enum Command {
    Snapshot {
        privacy: PrivacyConfig,
        self_pid: u32,
        response: mpsc::SyncSender<Result<SnapshotResult, String>>,
    },
}

/// One poll result from the AT-SPI connection.
pub enum SnapshotResult {
    NoFocus(String),
    SelfApp {
        context: AppContext,
        role: String,
        is_secure: bool,
    },
    Blocked {
        context: AppContext,
        role: String,
        is_secure: bool,
    },
    Context(AppContext, String, bool),
    Text {
        context: AppContext,
        role: String,
        text: String,
        is_secure: bool,
    },
}

/// Background listener backed by one current-thread Tokio runtime.
pub struct AtspiMonitor {
    commands: Option<async_mpsc::Sender<Command>>,
    available: Arc<AtomicBool>,
    unavailable_reason: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl AtspiMonitor {
    pub fn new(keystrokes_allowed: Arc<AtomicBool>) -> Self {
        let (commands, receiver) = async_mpsc::channel(4);
        let available = Arc::new(AtomicBool::new(false));
        let unavailable_reason =
            Arc::new(Mutex::new(Some("AT-SPI listener is starting".to_string())));
        let worker_available = Arc::clone(&available);
        let worker_reason = Arc::clone(&unavailable_reason);
        let worker_keystrokes_allowed = Arc::clone(&keystrokes_allowed);
        let worker = thread::Builder::new()
            .name("draftback-linux-atspi".to_string())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        set_reason(
                            &worker_reason,
                            format!("cannot start AT-SPI runtime: {error}"),
                        );
                        eprintln!("warning: cannot start AT-SPI runtime: {error}");
                        return;
                    }
                };
                runtime.block_on(run_monitor(
                    receiver,
                    worker_available,
                    worker_reason,
                    worker_keystrokes_allowed,
                ));
            })
            .ok();

        if worker.is_none() {
            eprintln!("warning: cannot start AT-SPI listener thread");
            set_reason(
                &unavailable_reason,
                "cannot start AT-SPI listener thread".to_string(),
            );
        }
        let commands = worker.as_ref().map(|_| commands);

        Self {
            commands,
            available,
            unavailable_reason,
            thread: worker,
        }
    }

    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::Acquire)
    }

    pub fn snapshot(
        &self,
        privacy: &PrivacyConfig,
        self_pid: u32,
    ) -> Result<SnapshotResult, String> {
        let Some(commands) = &self.commands else {
            return Err(self.reason());
        };
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        commands
            .try_send(Command::Snapshot {
                privacy: privacy.clone(),
                self_pid,
                response: response_tx,
            })
            .map_err(|error| format!("AT-SPI listener is unavailable: {error}"))?;
        response_rx
            .recv_timeout(Duration::from_millis(500))
            .map_err(|error| format!("AT-SPI focus query timed out: {error}"))?
    }

    fn reason(&self) -> String {
        self.unavailable_reason
            .lock()
            .ok()
            .and_then(|reason| reason.clone())
            .unwrap_or_else(|| "AT-SPI is unavailable".to_string())
    }
}

impl Drop for AtspiMonitor {
    fn drop(&mut self) {
        self.commands.take();
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

async fn run_monitor(
    mut commands: async_mpsc::Receiver<Command>,
    available: Arc<AtomicBool>,
    unavailable_reason: Arc<Mutex<Option<String>>>,
    keystrokes_allowed: Arc<AtomicBool>,
) {
    let connection = match AccessibilityConnection::new().await {
        Ok(connection) => connection,
        Err(error) => {
            eprintln!("warning: AT-SPI session bus unavailable: {error}");
            set_reason(
                &unavailable_reason,
                format!("AT-SPI session bus unavailable: {error}"),
            );
            answer_unavailable(commands, unavailable_reason).await;
            return;
        }
    };
    if let Err(error) = connection.register_event::<StateChangedEvent>().await {
        eprintln!("warning: cannot register AT-SPI focus listener: {error}");
        set_reason(
            &unavailable_reason,
            format!("cannot register AT-SPI focus listener: {error}"),
        );
        answer_unavailable(commands, unavailable_reason).await;
        return;
    }

    let mut events = connection.event_stream();
    let mut focused =
        match tokio::time::timeout(Duration::from_millis(300), find_current_focus(&connection))
            .await
        {
            Ok(Ok(focused)) => focused,
            Ok(Err(reason)) => {
                eprintln!("notice: initial AT-SPI focus query failed: {reason}");
                None
            }
            Err(_) => {
                eprintln!("notice: initial AT-SPI focus query timed out");
                None
            }
        };
    available.store(true, Ordering::Release);
    set_reason(&unavailable_reason, String::new());
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(Command::Snapshot { privacy, self_pid, response }) = command else {
                    break;
                };
                let result = match focused.as_ref() {
                    Some(reference) => {
                        match tokio::time::timeout(
                            Duration::from_millis(400),
                            read_focused(&connection, reference, &privacy, self_pid),
                        ).await {
                            Ok(result) => result,
                            Err(_) => Err("AT-SPI focused-element query timed out".to_string()),
                        }
                    }
                    None => Ok(SnapshotResult::NoFocus(
                        "AT-SPI has not reported a focused element yet".to_string(),
                    )),
                };
                let _ = response.send(result);
            }
            event = events.next() => {
                match event {
                    Some(Ok(event)) => {
                        if let Ok(changed) = StateChangedEvent::try_from(event)
                            && changed.state == State::Focused
                        {
                            keystrokes_allowed.store(false, Ordering::Release);
                            if changed.enabled {
                                focused = Some(changed.item);
                            } else if focused.as_ref() == Some(&changed.item) {
                                focused = None;
                            }
                        }
                    }
                    Some(Err(error)) => {
                        keystrokes_allowed.store(false, Ordering::Release);
                        available.store(false, Ordering::Release);
                        eprintln!("warning: AT-SPI event stream failed: {error}");
                        set_reason(
                            &unavailable_reason,
                            format!("AT-SPI event stream failed: {error}"),
                        );
                        break;
                    }
                    None => {
                        keystrokes_allowed.store(false, Ordering::Release);
                        available.store(false, Ordering::Release);
                        eprintln!("warning: AT-SPI event stream ended");
                        set_reason(
                            &unavailable_reason,
                            "AT-SPI event stream ended".to_string(),
                        );
                        break;
                    }
                }
            }
        }
    }
}

async fn find_current_focus(
    connection: &AccessibilityConnection,
) -> Result<Option<atspi::ObjectRefOwned>, String> {
    let root = connection
        .root_accessible_on_registry()
        .await
        .map_err(|error| format!("cannot query AT-SPI registry root: {error}"))?;
    let roots = root
        .get_children()
        .await
        .map_err(|error| format!("cannot enumerate AT-SPI applications: {error}"))?;

    let mut pending = VecDeque::new();
    pending.extend(roots.into_iter().map(|reference| (reference, 0usize)));
    let mut inspected = 0usize;
    while let Some((reference, depth)) = pending.pop_front() {
        inspected += 1;
        if inspected > 1_024 || depth > 64 {
            break;
        }
        let Some(destination) = reference.name_as_str() else {
            continue;
        };
        let accessible = match AccessibleProxy::builder(connection.connection())
            .destination(destination)
            .and_then(|builder| builder.path(reference.path_as_str()))
        {
            Ok(builder) => match builder.build().await {
                Ok(proxy) => proxy,
                Err(_) => continue,
            },
            Err(_) => continue,
        };
        if accessible
            .get_state()
            .await
            .is_ok_and(|states| states.contains(State::Focused))
        {
            return Ok(Some(reference));
        }
        if depth < 64
            && let Ok(children) = accessible.get_children().await
        {
            pending.extend(children.into_iter().map(|child| (child, depth + 1)));
        }
    }
    Ok(None)
}

async fn answer_unavailable(
    mut commands: async_mpsc::Receiver<Command>,
    unavailable_reason: Arc<Mutex<Option<String>>>,
) {
    while let Some(Command::Snapshot { response, .. }) = commands.recv().await {
        let message = unavailable_reason
            .lock()
            .ok()
            .and_then(|reason| reason.clone())
            .unwrap_or_else(|| "AT-SPI is unavailable".to_string());
        let _ = response.send(Err(message));
    }
}

async fn read_focused(
    connection: &AccessibilityConnection,
    reference: &atspi::ObjectRefOwned,
    privacy: &PrivacyConfig,
    self_pid: u32,
) -> Result<SnapshotResult, String> {
    let destination = reference
        .name_as_str()
        .ok_or_else(|| "AT-SPI focus reference has no bus name".to_string())?;
    let path = reference.path_as_str();
    let accessible = AccessibleProxy::builder(connection.connection())
        .destination(destination)
        .map_err(|error| format!("invalid AT-SPI destination: {error}"))?
        .path(path)
        .map_err(|error| format!("invalid AT-SPI object path: {error}"))?
        .build()
        .await
        .map_err(|error| format!("cannot open focused AT-SPI element: {error}"))?;

    let role = accessible
        .get_role()
        .await
        .map_err(|error| format!("cannot read AT-SPI role: {error}"))?;
    let role_name = accessible
        .get_role_name()
        .await
        .unwrap_or_else(|_| format!("{role:?}"));
    let is_secure = role == Role::PasswordText;

    let app_ref = accessible
        .get_application()
        .await
        .map_err(|error| format!("cannot identify focused application: {error}"))?;
    let (app_name, app_attributes) = if app_ref.is_null() {
        (destination.to_string(), Default::default())
    } else {
        let app_proxy = AccessibleProxy::builder(connection.connection())
            .destination(app_ref.name_as_str().unwrap_or(destination))
            .map_err(|error| format!("invalid AT-SPI application destination: {error}"))?
            .path(app_ref.path_as_str())
            .map_err(|error| format!("invalid AT-SPI application path: {error}"))?
            .build()
            .await
            .map_err(|error| format!("cannot open AT-SPI application object: {error}"))?;
        let app_name = app_proxy
            .name()
            .await
            .ok()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| destination.to_string());
        (
            app_name,
            app_proxy.get_attributes().await.unwrap_or_default(),
        )
    };
    let bundle_id = ["desktop-id", "application-id", "gtk-application-id"]
        .iter()
        .find_map(|key| app_attributes.get(*key).cloned())
        .or_else(|| {
            let name = app_name.trim();
            (!name.is_empty()).then(|| name.to_string())
        });
    let context = AppContext {
        app_name,
        bundle_id,
        window_title: None,
    };

    let process_id = match DBusProxy::new(connection.connection()).await {
        Ok(proxy) => match zbus::names::BusName::try_from(destination) {
            Ok(destination) => proxy.get_connection_unix_process_id(destination).await.ok(),
            Err(_) => None,
        },
        Err(_) => None,
    };
    if process_id == Some(self_pid) || crate::is_self_app(&context) {
        return Ok(SnapshotResult::SelfApp {
            context,
            role: role_name,
            is_secure,
        });
    }

    // Secure roles and denylisted apps are rejected before querying Text or Value.
    if !crate::context_is_allowed(privacy, &context, is_secure) {
        return Ok(SnapshotResult::Blocked {
            context,
            role: role_name,
            is_secure,
        });
    }

    let interfaces = accessible
        .get_interfaces()
        .await
        .map_err(|error| format!("cannot read AT-SPI interfaces: {error}"))?;
    if interfaces.contains(Interface::Text) {
        let text_proxy = TextProxy::builder(connection.connection())
            .destination(destination)
            .map_err(|error| format!("invalid AT-SPI text destination: {error}"))?
            .path(path)
            .map_err(|error| format!("invalid AT-SPI text path: {error}"))?
            .build()
            .await
            .map_err(|error| format!("cannot open AT-SPI text interface: {error}"))?;
        let count = text_proxy
            .character_count()
            .await
            .map_err(|error| format!("cannot read AT-SPI text length: {error}"))?
            .max(0);
        let max_chars = i32::try_from(DEFAULT_MAX_SNAPSHOT_BYTES / 4).unwrap_or(i32::MAX);
        let start = if count > max_chars {
            text_proxy
                .caret_offset()
                .await
                .unwrap_or(0)
                .clamp(0, count)
                .saturating_sub(max_chars / 2)
                .clamp(0, count - max_chars)
        } else {
            0
        };
        let end = count.min(start.saturating_add(max_chars));
        let text = text_proxy
            .get_text(start, end)
            .await
            .map_err(|error| format!("cannot read AT-SPI text: {error}"))?;
        return Ok(SnapshotResult::Text {
            context,
            role: role_name,
            text,
            is_secure,
        });
    }

    if interfaces.contains(Interface::Value) {
        let value_proxy = ValueProxy::builder(connection.connection())
            .destination(destination)
            .map_err(|error| format!("invalid AT-SPI value destination: {error}"))?
            .path(path)
            .map_err(|error| format!("invalid AT-SPI value path: {error}"))?
            .build()
            .await
            .map_err(|error| format!("cannot open AT-SPI value interface: {error}"))?;
        if let Ok(text) = value_proxy.text().await
            && !text.is_empty()
        {
            return Ok(SnapshotResult::Text {
                context,
                role: role_name,
                text: truncate_to_max_bytes(text),
                is_secure,
            });
        }
    }

    Ok(SnapshotResult::Context(context, role_name, is_secure))
}

fn truncate_to_max_bytes(mut text: String) -> String {
    if text.len() <= DEFAULT_MAX_SNAPSHOT_BYTES {
        return text;
    }
    let mut end = DEFAULT_MAX_SNAPSHOT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

fn set_reason(reason: &Mutex<Option<String>>, message: String) {
    if let Ok(mut current) = reason.lock() {
        *current = (!message.is_empty()).then_some(message);
    }
}
