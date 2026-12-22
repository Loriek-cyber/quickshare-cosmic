#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

#[macro_use]
extern crate log;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rqs_lib::channel::{ChannelDirection, ChannelMessage};
use rqs_lib::{EndpointInfo, SendInfo, State, Visibility, RQS};
use store::get_startminimized;
#[cfg(target_os = "macos")]
use tauri::image::Image;
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager, Window, WindowEvent,
};
use tauri_plugin_autostart::MacosLauncher;
use tokio::sync::{broadcast, mpsc, watch};

use crate::logger::set_up_logging;
use crate::notification::{send_request_notification, send_temporarily_notification};
use crate::store::{
    get_device_display_name, get_download_path, get_port, get_realclose, get_visibility,
    init_default, set_visibility,
};

mod cmds;
mod localsend;
mod logger;
mod notification;
mod store;

pub struct AppState {
    pub message_sender: broadcast::Sender<ChannelMessage>,
    pub dch_sender: broadcast::Sender<EndpointInfo>,
    pub visibility_sender: Arc<Mutex<watch::Sender<Visibility>>>,
    pub sender_file: mpsc::Sender<SendInfo>,
    pub ble_receiver: broadcast::Receiver<()>,
    pub rqs: Mutex<RQS>,
    pub pending_share_files: Mutex<Vec<String>>,
}

#[tauri::command]
fn take_pending_share_files(state: tauri::State<'_, AppState>) -> Vec<String> {
    match state.pending_share_files.lock() {
        Ok(mut pending) => std::mem::take(&mut *pending),
        Err(_) => Vec::new(),
    }
}

fn percent_decode_uri(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn extract_share_paths(args: &[String], cwd: Option<&str>) -> Vec<String> {
    let mut paths = Vec::new();
    let mut after_double_dash = false;

    for raw in args.iter().skip(1) {
        if !after_double_dash {
            if raw == "--" {
                after_double_dash = true;
                continue;
            }
            if raw.starts_with('-') {
                continue;
            }
        }

        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }

        let decoded = if let Some(uri_path) = trimmed.strip_prefix("file://") {
            let uri_path = uri_path.strip_prefix("localhost").unwrap_or(uri_path);
            percent_decode_uri(uri_path)
        } else {
            trimmed.to_string()
        };

        let candidate = PathBuf::from(&decoded);
        let resolved = if candidate.is_absolute() {
            candidate
        } else if let Some(base) = cwd.filter(|c| !c.is_empty()) {
            Path::new(base).join(candidate)
        } else if let Ok(dir) = std::env::current_dir() {
            dir.join(candidate)
        } else {
            candidate
        };

        if resolved.is_file() {
            let s = resolved.to_string_lossy().into_owned();
            if !paths.contains(&s) {
                paths.push(s);
            }
        }
    }

    paths
}

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    // Define tauri async runtime to be tokio
    tauri::async_runtime::set(tokio::runtime::Handle::current());

    // Build and run Tauri app
    tauri::Builder::default()
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            trace!("tauri_plugin_single_instance: instance already running");
            let share_paths = extract_share_paths(&argv, Some(&cwd));
            if !share_paths.is_empty() {
                info!("single_instance received share paths: {:?}", &share_paths);
                if let Some(state) = app.try_state::<AppState>() {
                    if let Ok(mut pending) = state.pending_share_files.lock() {
                        *pending = share_paths;
                    }
                }
                let _ = app.emit("rs2js_share_files", ());
            }
            open_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .invoke_handler(tauri::generate_handler![
            cmds::change_device_name,
            cmds::change_download_path,
            cmds::change_visibility,
            cmds::start_discovery,
            cmds::stop_discovery,
            cmds::get_hostname,
            cmds::send_payload,
            cmds::send_to_rs,
            cmds::list_themes,
            cmds::get_themes_dir,
            cmds::list_languages,
            cmds::get_languages_dir,
            cmds::copy_received_files,
            cmds::read_clipboard_for_send,
            cmds::bluetooth_status,
            cmds::get_file_preview,
            take_pending_share_files,
        ])
        .setup(|app| {
            // Setting up logging inside file for the app
            set_up_logging(app.app_handle())?;

            debug!("Starting setup of RQuickShare app");

            // Initialize default values for the store
            init_default(app.app_handle());

            // Initialize system Tray
            let name = MenuItemBuilder::new("RQuickShare")
                .enabled(false)
                .build(app)?;
            let show = MenuItemBuilder::with_id("show", "Mostra / Nascondi").build(app)?;
            let quit = MenuItemBuilder::with_id("quit", "Quit").build(app)?;
            let menu = MenuBuilder::new(app)
                .item(&name)
                .separator()
                .items(&[&show, &quit])
                .build()?;

            #[cfg(target_os = "macos")]
            let icon = Image::from_bytes(include_bytes!("../icons/tray.png")).unwrap();
            #[cfg(not(target_os = "macos"))]
            let icon = app.default_window_icon().unwrap().clone();

            let tray = TrayIconBuilder::new()
                .icon(icon)
                .menu(&menu)
                .show_menu_on_left_click(true)
                .on_tray_icon_event(|tray, event| {
                    if let tauri::tray::TrayIconEvent::Click {
                        button: tauri::tray::MouseButton::Right | tauri::tray::MouseButton::Middle,
                        button_state: tauri::tray::MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_main_window(tray.app_handle());
                    }
                })
                .on_menu_event(move |app, event| match event.id().as_ref() {
                    "show" => {
                        trace!("tray_show_toggle");
                        toggle_main_window(app);
                    }
                    "quit" => {
                        trace!("tray_quit");
                        kill_app(app.app_handle());
                    }
                    _ => (),
                })
                .build(app)?;

            let _ = tray.set_icon_as_template(true);

            // Fetch initial configuration values
            let visibility = get_visibility(app.app_handle());
            let port_number = get_port(app.app_handle());
            let download_path = get_download_path(app.app_handle());
            let device_display_name = get_device_display_name(app.app_handle());

            let initial_args: Vec<String> = std::env::args().collect();
            let initial_share_paths = extract_share_paths(&initial_args, None);
            if !initial_share_paths.is_empty() {
                info!("startup received share paths: {:?}", &initial_share_paths);
            }

            let app_handle = app.app_handle().clone();
            // This is not optimal, but until I find a better way to init log
            // (inside file and stdout) before starting the lib, I'll keep it as
            // is. This allow me to get the whole log :)
            tokio::task::block_in_place(|| {
                tauri::async_runtime::block_on(async move {
                    trace!("Beginning of RQS start");
                    // Start the RQuickShare service
                    let mut rqs = RQS::new(visibility, port_number, download_path);
                    if let Some(name) = device_display_name {
                        rqs.set_device_name(name);
                    }
                    let (sender_file, ble_receiver) = rqs.run().await.unwrap();

                    // Define state for tauri app
                    app_handle.manage(AppState {
                        message_sender: rqs.message_sender.clone(),
                        dch_sender: broadcast::channel(10).0,
                        visibility_sender: rqs.visibility_sender.clone(),
                        sender_file,
                        ble_receiver,
                        rqs: Mutex::new(rqs),
                        pending_share_files: Mutex::new(initial_share_paths),
                    });
                });
            });

            spawn_receiver_tasks(app.app_handle());
            localsend::spawn_localsend_server(app.app_handle().clone());
            Ok(())
        })
        .on_window_event(handle_window_event)
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| match event {
            tauri::RunEvent::Ready { .. } => {
                trace!("RunEvent::Ready");
                let has_pending_share = app_handle
                    .try_state::<AppState>()
                    .and_then(|s| s.pending_share_files.lock().ok().map(|v| !v.is_empty()))
                    .unwrap_or(false);
                if has_pending_share {
                    open_main_window(app_handle);
                } else if get_startminimized(app_handle) {
                    #[cfg(not(target_os = "macos"))]
                    app_handle
                        .get_webview_window("main")
                        .unwrap()
                        .hide()
                        .unwrap();
                    #[cfg(target_os = "macos")]
                    app_handle.hide().unwrap();
                }
            }
            tauri::RunEvent::ExitRequested { code, .. } => {
                trace!("RunEvent::ExitRequested");
                if code != Some(-1) {
                    kill_app(app_handle);
                }
            }
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                trace!("RunEvent::Reopen");
                open_main_window(app_handle);
            }
            _ => {}
        });

    info!("Application stopped");
    Ok(())
}

fn spawn_receiver_tasks(app_handle: &AppHandle) {
    let capp_handle = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        let state: tauri::State<'_, AppState> = capp_handle.state();
        let mut receiver = state.message_sender.subscribe();

        loop {
            let rinfo = receiver.recv().await;

            match rinfo {
                Ok(info) => {
                    if info.state.as_ref().unwrap_or(&State::Initial)
                        == &State::WaitingForUserConsent
                    {
                        let name = info
                            .meta
                            .as_ref()
                            .and_then(|meta| meta.source.as_ref())
                            .map(|source| source.name.clone())
                            .unwrap_or_else(|| "Unknown".to_string());
                        send_request_notification(name, info.id.clone(), &capp_handle);
                    }
                    rs2js_channelmessage(info, &capp_handle);
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    warn!("RecvError: message_sender lagged by {n} messages");
                }
                Err(broadcast::error::RecvError::Closed) => {
                    debug!("message_sender closed, exiting receiver task");
                    break;
                }
            }
        }
    });

    let capp_handle = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        let state: tauri::State<'_, AppState> = capp_handle.state();
        let mut dch_receiver = state.dch_sender.subscribe();

        loop {
            let rinfo = dch_receiver.recv().await;

            match rinfo {
                Ok(info) => rs2js_endpointinfo(info, &capp_handle),
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    warn!("RecvError: dch_sender lagged by {n} messages");
                }
                Err(broadcast::error::RecvError::Closed) => {
                    debug!("dch_sender closed, exiting receiver task");
                    break;
                }
            }
        }
    });

    let capp_handle = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        let state: tauri::State<'_, AppState> = capp_handle.state();
        let mut visibility_receiver = state.visibility_sender.lock().unwrap().subscribe();

        loop {
            let rinfo = visibility_receiver.changed().await;

            match rinfo {
                Ok(_) => {
                    let v = visibility_receiver.borrow_and_update();
                    let _ = set_visibility(&capp_handle, *v);
                }
                Err(e) => {
                    debug!("visibility_receiver closed ({e}), exiting receiver task");
                    break;
                }
            }
        }
    });

    let capp_handle = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        let state: tauri::State<'_, AppState> = capp_handle.state();
        let mut ble_receiver = state.ble_receiver.resubscribe();
        let mut last_sent = std::time::Instant::now() - std::time::Duration::from_secs(120);

        loop {
            let rinfo = ble_receiver.recv().await;

            match rinfo {
                Ok(_) => {
                    let v = get_visibility(&capp_handle);
                    trace!("Tauri: ble received: {:?}", v);

                    if v == Visibility::Invisible
                        && last_sent.elapsed() >= std::time::Duration::from_secs(120)
                    {
                        send_temporarily_notification(&capp_handle);
                        last_sent = std::time::Instant::now();
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    warn!("RecvError: ble_receiver lagged by {n} messages");
                }
                Err(broadcast::error::RecvError::Closed) => {
                    debug!("ble_receiver closed, exiting receiver task");
                    break;
                }
            }
        }
    });
}

fn handle_window_event(w: &Window, event: &WindowEvent) {
    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        if get_realclose(w.app_handle()) {
            trace!("handle_window_event: real close");
            return;
        }

        trace!("handle_window_event: prevent close");
        w.hide().unwrap();
        api.prevent_close();
    }
}

fn rs2js_channelmessage(message: ChannelMessage, manager: &AppHandle) {
    if message.direction == ChannelDirection::FrontToLib {
        return;
    }

    info!("rs2js_channelmessage: {:?}", &message);
    manager.emit("rs2js_channelmessage", &message).unwrap();
}

fn rs2js_endpointinfo(message: EndpointInfo, manager: &AppHandle) {
    info!("rs2js_endpointinfo: {:?}", &message);
    manager.emit("rs2js_endpointinfo", &message).unwrap();
}

fn open_main_window(app_handle: &AppHandle) {
    if let Some(webview_window) = app_handle.get_webview_window("main") {
        let _ = webview_window.unminimize();
        let _ = webview_window.show();
        let _ = webview_window.set_focus();
        return;
    }

    warn!("open_main_window: no main window found");
}

fn toggle_main_window(app_handle: &AppHandle) {
    if let Some(webview_window) = app_handle.get_webview_window("main") {
        if webview_window.is_visible().unwrap_or(false) {
            let _ = webview_window.hide();
        } else {
            let _ = webview_window.show();
            let _ = webview_window.set_focus();
        }
        return;
    }

    warn!("toggle_main_window: no main window found");
}

fn kill_app(app_handle: &AppHandle) {
    let state: tauri::State<'_, AppState> = app_handle.state();

    tokio::task::block_in_place(|| {
        #[allow(clippy::await_holding_lock)]
        tauri::async_runtime::block_on(async move {
            let _ = state.rqs.lock().unwrap().stop().await;
        });
    });

    app_handle.exit(-1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_share_paths_handles_files_uris_flags_and_dirs() {
        let tmp = std::env::temp_dir().join(format!(
            "rquickshare_cli_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let file_plain = tmp.join("hello world.txt");
        let file_dash = tmp.join("-leading-dash.txt");
        let subdir = tmp.join("folder");
        std::fs::write(&file_plain, b"a").unwrap();
        std::fs::write(&file_dash, b"b").unwrap();
        std::fs::create_dir_all(&subdir).unwrap();

        let encoded_uri = format!(
            "file://{}/hello%20world.txt",
            tmp.to_string_lossy()
        );
        let args = vec![
            "/usr/local/bin/rquickshare".to_string(),
            "--unknown-flag".to_string(),
            encoded_uri,
            subdir.to_string_lossy().into_owned(),
            "--".to_string(),
            "-leading-dash.txt".to_string(),
            file_plain.to_string_lossy().into_owned(), // duplicate
        ];

        let result = extract_share_paths(&args, Some(&tmp.to_string_lossy()));
        assert_eq!(
            result,
            vec![
                file_plain.to_string_lossy().into_owned(),
                file_dash.to_string_lossy().into_owned(),
            ]
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
