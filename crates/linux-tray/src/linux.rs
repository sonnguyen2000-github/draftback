use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use draftback_desktop_ipc::protocol::{DaemonStatusDto, IpcRequest, IpcResponse};
use draftback_desktop_ipc::unix::{UnixIpcClient, default_socket_path};
use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, ToolTip};

use draftback_linux_tray::{UiTab, pause_menu_label, resolve_binary};

const RETRY_INTERVAL: Duration = Duration::from_secs(4);
const STATUS_INTERVAL: Duration = Duration::from_secs(3);
const ICON_BYTES: &[u8] = include_bytes!("../../app/ui/app-icon.png");

#[derive(Debug)]
enum TrayCommand {
    OpenUi(UiTab),
    TogglePause,
    Quit,
}

#[derive(Clone)]
struct TrayState {
    sender: Sender<TrayCommand>,
    paused: Option<bool>,
    status_text: String,
}

impl TrayState {
    fn new(sender: Sender<TrayCommand>) -> Self {
        Self {
            sender,
            paused: None,
            status_text: "Daemon status: checking…".to_string(),
        }
    }

    fn menu_item(&self, label: impl Into<String>, command: TrayCommand) -> MenuItem<Self> {
        let sender = self.sender.clone();
        StandardItem {
            label: label.into(),
            activate: Box::new(move |_| {
                let _ = sender.send(command_for_menu(&command));
            }),
            ..Default::default()
        }
        .into()
    }
}

fn command_for_menu(command: &TrayCommand) -> TrayCommand {
    match command {
        TrayCommand::OpenUi(tab) => TrayCommand::OpenUi(*tab),
        TrayCommand::TogglePause => TrayCommand::TogglePause,
        TrayCommand::Quit => TrayCommand::Quit,
    }
}

impl ksni::Tray for TrayState {
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        "draftback".to_string()
    }

    fn title(&self) -> String {
        "Draftback".to_string()
    }

    fn icon_name(&self) -> String {
        "draftback".to_string()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        static ICON: OnceLock<Vec<Icon>> = OnceLock::new();
        ICON.get_or_init(|| decode_icon(ICON_BYTES).unwrap_or_default())
            .clone()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            icon_name: self.icon_name(),
            title: "Draftback".to_string(),
            description: self.status_text.clone(),
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut status = StandardItem {
            label: self.status_text.clone(),
            enabled: false,
            ..Default::default()
        };
        status.visible = true;
        vec![
            status.into(),
            MenuItem::Separator,
            self.menu_item("Open Drafts", TrayCommand::OpenUi(UiTab::Drafts)),
            self.menu_item("Settings", TrayCommand::OpenUi(UiTab::Settings)),
            self.menu_item("About", TrayCommand::OpenUi(UiTab::About)),
            MenuItem::Separator,
            self.menu_item(pause_menu_label(self.paused), TrayCommand::TogglePause),
            self.menu_item("Quit", TrayCommand::Quit),
        ]
    }
}

pub fn run() {
    let (sender, receiver) = mpsc::channel();
    loop {
        match TrayState::new(sender.clone()).spawn() {
            Ok(handle) => {
                eprintln!("Draftback tray is connected to the StatusNotifierWatcher");
                if run_connected(&handle, &receiver) {
                    handle.shutdown().wait();
                    break;
                }
                handle.shutdown().wait();
                eprintln!("Draftback tray service ended; retrying");
            }
            Err(error) => {
                eprintln!("Draftback tray unavailable ({error}); retrying in 4 seconds");
                thread::sleep(RETRY_INTERVAL);
            }
        }
    }
}

fn run_connected(
    handle: &ksni::blocking::Handle<TrayState>,
    receiver: &Receiver<TrayCommand>,
) -> bool {
    let mut next_status = std::time::Instant::now();
    loop {
        match receiver.recv_timeout(STATUS_INTERVAL) {
            Ok(TrayCommand::OpenUi(tab)) => match launch_ui(tab) {
                Ok(()) => {}
                Err(error) => {
                    eprintln!("Draftback tray could not open UI: {error}");
                    update_tray(handle, None, format!("UI unavailable: {error}"));
                }
            },
            Ok(TrayCommand::TogglePause) => {
                let result = request(IpcRequest::Status)
                    .and_then(decode::<DaemonStatusDto>)
                    .and_then(|status| {
                        request(IpcRequest::SetPaused {
                            paused: !status.paused,
                        })?;
                        status_request()
                    });
                match result {
                    Ok(status) => set_status(handle, status),
                    Err(error) => update_tray(handle, None, format!("Daemon unavailable: {error}")),
                }
                next_status = std::time::Instant::now() + STATUS_INTERVAL;
            }
            Ok(TrayCommand::Quit) => {
                if let Err(error) = request(IpcRequest::Quit) {
                    eprintln!("Draftback tray could not stop daemon: {error}");
                }
                return true;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return true,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        if std::time::Instant::now() >= next_status {
            match status_request() {
                Ok(status) => set_status(handle, status),
                Err(error) => update_tray(handle, None, format!("Daemon unavailable: {error}")),
            }
            next_status = std::time::Instant::now() + STATUS_INTERVAL;
        }
        if handle.is_closed() {
            return false;
        }
    }
}

fn set_status(handle: &ksni::blocking::Handle<TrayState>, status: DaemonStatusDto) {
    let paused = status.paused;
    let text = if let Some(error) = status.store_error {
        format!("Daemon connected · storage warning: {error}")
    } else if status.store_ready {
        format!(
            "Daemon connected · {}",
            if paused { "paused" } else { "capturing" }
        )
    } else {
        "Daemon connected · vault not ready".to_string()
    };
    update_tray(handle, Some(paused), text);
}

fn update_tray(
    handle: &ksni::blocking::Handle<TrayState>,
    paused: Option<bool>,
    status_text: String,
) {
    let _ = handle.update(|tray| {
        tray.paused = paused;
        tray.status_text = status_text;
    });
}

fn status_request() -> Result<DaemonStatusDto, String> {
    request(IpcRequest::Status).and_then(decode)
}

fn request(request: IpcRequest) -> Result<IpcResponse, String> {
    let path = default_socket_path()?;
    UnixIpcClient::new(path).request(&request)
}

fn decode<T: serde::de::DeserializeOwned>(response: IpcResponse) -> Result<T, String> {
    if !response.ok {
        return Err(response
            .error
            .unwrap_or_else(|| "daemon rejected IPC request".to_string()));
    }
    let payload = response
        .data
        .ok_or_else(|| "daemon returned no IPC payload".to_string())?;
    serde_json::from_value(payload).map_err(|error| format!("invalid daemon response: {error}"))
}

fn launch_ui(tab: UiTab) -> Result<(), String> {
    let current_exe =
        std::env::current_exe().map_err(|error| format!("cannot locate tray binary: {error}"))?;
    let binary = resolve_binary(
        "draftback-ui",
        Path::new(&current_exe),
        std::env::var_os("PATH").as_deref(),
    )
    .ok_or_else(|| "draftback-ui was not found beside draftback-tray or in PATH".to_string())?;
    Command::new(binary)
        .args(["--tab", tab.as_str()])
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("failed to start draftback-ui: {error}"))
}

fn decode_icon(bytes: &[u8]) -> Result<Vec<Icon>, String> {
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("invalid embedded tray icon: {error}"))?;
    let mut buffer = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| format!("could not decode embedded tray icon: {error}"))?;
    let pixels = &buffer[..info.buffer_size()];
    let mut argb = Vec::with_capacity((info.width * info.height * 4) as usize);
    match info.color_type {
        png::ColorType::Rgba => {
            for rgba in pixels.chunks_exact(4) {
                argb.extend_from_slice(&[rgba[3], rgba[0], rgba[1], rgba[2]]);
            }
        }
        png::ColorType::Rgb => {
            for rgb in pixels.chunks_exact(3) {
                argb.extend_from_slice(&[255, rgb[0], rgb[1], rgb[2]]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for gray_alpha in pixels.chunks_exact(2) {
                argb.extend_from_slice(&[
                    gray_alpha[1],
                    gray_alpha[0],
                    gray_alpha[0],
                    gray_alpha[0],
                ]);
            }
        }
        png::ColorType::Grayscale => {
            for gray in pixels {
                argb.extend_from_slice(&[255, *gray, *gray, *gray]);
            }
        }
        png::ColorType::Indexed => {
            return Err("PNG decoder left tray icon in indexed color format".to_string());
        }
    }
    Ok(vec![Icon {
        width: i32::try_from(info.width).map_err(|_| "tray icon width is too large")?,
        height: i32::try_from(info.height).map_err(|_| "tray icon height is too large")?,
        data: argb,
    }])
}
