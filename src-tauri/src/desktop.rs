mod commands;
mod media_check;
mod dns_check;
mod network;
mod gui_instance;
mod warp;
mod warp_usque;
mod smart_route;
mod tunnels;
mod vpn;
mod engine;
mod svc_client;
mod svc_ipc;
mod platform;
mod tailscale;

use std::sync::Arc;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Listener, Manager};
use tauri_plugin_dialog::DialogExt;

use commands::AppState;
use commands::CachedBinaries;
use engine::supervisor::Supervisor;
use crate::platform::privileges::{ensure_elevated, is_elevated};

const EXIT_NODE_PREFIX: &str = "exitnode:";
const EXIT_NODE_NONE_ID: &str = "exitnode:none";

/// One row of the tray "Exit-node" submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExitNodeOption {
    /// Menu id: `exitnode:none` or `exitnode:<node id>`.
    id: String,
    label: String,
    checked: bool,
    enabled: bool,
}

fn exit_node_options(status: Option<&crate::tailscale::types::RawStatus>) -> Vec<ExitNodeOption> {
    let active_id = status
        .and_then(|s| s.exit_node_status.as_ref())
        .map(|e| e.id.clone())
        .filter(|id| !id.is_empty());
    let active_ips: Vec<String> = status
        .and_then(|s| s.exit_node_status.as_ref())
        .map(|e| e.tailscale_ips.clone())
        .unwrap_or_default();
    let mut options = vec![ExitNodeOption {
        id: EXIT_NODE_NONE_ID.to_string(),
        label: "Без exit-node".to_string(),
        checked: active_id.is_none(),
        // The CLI can only switch an exit node while the backend is connected.
        enabled: status.is_some_and(|s| s.backend_state == "Running"),
    }];
    let Some(status) = status else {
        return options;
    };
    for peer in status.peers().into_iter().filter(|p| p.exit_node_option) {
        let checked = active_id.as_deref() == Some(peer.id.as_str())
            || peer
                .tailscale_ips
                .iter()
                .any(|ip| active_ips.iter().any(|a| a.split('/').next() == Some(ip.as_str())));
        let mut label = if peer.host_name.is_empty() {
            peer.dns_name.trim_end_matches('.').to_string()
        } else {
            peer.host_name.clone()
        };
        if peer.online == Some(false) {
            label.push_str(" (не в сети)");
        }
        options.push(ExitNodeOption {
            id: format!("{EXIT_NODE_PREFIX}{}", peer.id),
            label,
            checked,
            enabled: true,
        });
    }
    options
}

/// Changes to the submenu alone force a rebuild; the pause flag affects the
/// "Включить обход" label.
fn exit_menu_key(options: &[ExitNodeOption], paused: bool) -> String {
    let mut key = String::from(if paused { "paused|" } else { "active|" });
    for o in options {
        key.push_str(&o.id);
        key.push('=');
        key.push_str(if o.checked { "1" } else { "0" });
        key.push_str(&o.label);
        key.push(';');
    }
    key
}

fn build_tray_menu(
    app: &tauri::AppHandle,
    paused: bool,
    options: &[ExitNodeOption],
) -> tauri::Result<Menu<tauri::Wry>> {
    let toggle_item = MenuItem::with_id(app, "toggle", "Открыть окно zapret2", true, None::<&str>)?;
    let start_item = MenuItem::with_id(
        app,
        "start",
        if paused {
            "Включить обход (пауза: exit-node Tailscale)"
        } else {
            "Включить обход"
        },
        true,
        None::<&str>,
    )?;
    let stop_item = MenuItem::with_id(app, "stop", "Выключить обход", true, None::<&str>)?;
    let exit_items: Vec<CheckMenuItem<tauri::Wry>> = options
        .iter()
        .map(|o| {
            CheckMenuItem::with_id(
                app,
                o.id.as_str(),
                o.label.as_str(),
                o.enabled,
                o.checked,
                None::<&str>,
            )
        })
        .collect::<tauri::Result<_>>()?;
    let exit_refs: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = exit_items
        .iter()
        .map(|i| i as &dyn tauri::menu::IsMenuItem<tauri::Wry>)
        .collect();
    let exit_submenu = Submenu::with_items(app, "Exit-node", true, &exit_refs)?;
    let quit_item = MenuItem::with_id(app, "quit", "Выход из программы", true, None::<&str>)?;
    Menu::with_items(
        app,
        &[
            &toggle_item,
            &start_item,
            &stop_item,
            &exit_submenu,
            &quit_item,
        ],
    )
}

/// Extra Chromium flags for the main window, mirroring the old
/// tauri.conf.json value (the window is built in code now, issue #8).
const ADDITIONAL_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required";

#[tokio::main]
async fn main() {
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--vpn-guard")) {
        tunnels::guard_worker();
        return;
    }
    // Update helper mode: the staged binary performs the install swap
    // after the GUI that handed off has exited (see
    // platform::windows::updater::run_update_helper). Must run before
    // any UI, WebView2 or elevation work — the helper just moves files
    // and relaunches, inheriting the handing-off process's token.
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().collect();
        if let Some(pos) = args.iter().position(|a| a == "--apply-update") {
            match args.get(pos + 1) {
                Some(plan) => std::process::exit(
                    crate::platform::updater::run_update_helper(std::path::Path::new(plan)),
                ),
                None => std::process::exit(1),
            }
        }
    }

    // 0. WebView2 pre-flight: the UI cannot render without the system WebView2
    //    runtime. Show a plain-language dialog instead of a raw framework error.
    #[cfg(windows)]
    let _installer_guard = unsafe {
        // Inno Setup checks this handle before replacing or deleting files.
        // It remains open for the entire GUI lifetime, including time in tray.
        windows::Win32::System::Threading::CreateMutexW(None, false,
            windows::core::w!("Global\\zapret2-gui-install-running")).ok()
    };
    crate::platform::webview_check::ensure_webview2();

    // 1. Enforce Administrator elevation for WinDivert driver registration.
    //    If the user declines the UAC prompt, the app still starts but the UI shows
    //    an admin gate and engine start is refused until elevated (see start_supervisor).
    let elevated = is_elevated().unwrap_or(false);
    if !elevated {
        // Attempt automatic UAC elevation
        if let Err(e) = ensure_elevated() {
            eprintln!("Warning: Failed to auto-elevate: {}", e);
        }
    }

    let is_autostart = gui_instance::background_launch(std::env::args().skip(1));
    let activation = gui_instance::Activation::default();
    tauri::Builder::default()
        .manage(dns_check::Checks::default())
        // Must run before any other plugin, logging or service attachment.
        .plugin(activation.plugin())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // Intercept close button and hide to system tray instead of terminating
                api.prevent_close();
                if let Some(main) = window.get_webview_window(window.label()) {
                    let _ = gui_instance::hide(&main);
                } else {
                    let _ = window.hide();
                }
            }
        })
        .setup(move |app| {
            // Only the primary GUI owns a log writer, a job object and a bridge.
            let supervisor = Arc::new(Supervisor::new()?);
            let tgproxy = Arc::new(engine::tgproxy::TgProxyManager::new(supervisor.clone()));
            let vpn = Arc::new(vpn::Vpn::new());
            let warp_usque = Arc::new(warp_usque::WarpUsqueManager::new());
            let diagnostics = Arc::new(engine::DiagnosticsService::new());
            let metrics = diagnostics.clone();
            app.listen("state-changed", move |_| metrics.invalidate());
            let (restored, recovery) = tokio::sync::oneshot::channel();
            app.manage(AppState {
                exit_started: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                start_gate: Arc::new(tokio::sync::RwLock::new(0)),
                backend: Arc::new(parking_lot::RwLock::new(
                    crate::svc_client::SupervisorBackend::Local(supervisor.clone()),
                )),
                diagnostics,
                strategy_probe_lock: tokio::sync::Mutex::new(()),
                cached_binaries: Arc::new(parking_lot::RwLock::new(CachedBinaries {
                    resolved: None,
                    resolved_at: None,
                })),
                sidecars: vec![vpn.clone(), warp_usque.clone() as Arc<dyn engine::managed::ManagedSidecar>],
                warp_usque,
                vpn,
                tgproxy: Arc::new(parking_lot::RwLock::new(
                    crate::svc_client::TgproxyBackend::Local(tgproxy.clone()),
                )),
                classifier_lock: Arc::new(tokio::sync::Mutex::new(())),
                classifier_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                classifier_restored: parking_lot::Mutex::new(Some(recovery)),
            });
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let state = handle.state::<AppState>();
                    if commands::ensure_not_exiting(&state).is_err() { break; }
                    if !state.warp_usque.is_running() && !state.vpn.active() && state.vpn.pending.lock().is_none() { continue; }
                    let mut rev = state.start_gate.write().await;
                    if commands::ensure_not_exiting(&state).is_err() { break; }
                    state.warp_usque.monitor(&state, &mut rev).await;
                    state.vpn.monitor(&state, *rev).await;
                    let pending = state.vpn.pending.lock().take();
                    if let Some(p) = pending {
                        if let Err(error) = p.resume(&state,*rev).await {
                            if !error.starts_with("Zapret restoration deferred:") { eprintln!("Tunnel restoration: {error}"); }
                        }
                    }
                }
            });
            let auto=app.handle().clone();
            tauri::async_runtime::spawn(async move {loop{tokio::time::sleep(std::time::Duration::from_secs(60)).await;let s=auto.state::<AppState>();if commands::ensure_not_exiting(&s).is_err(){break} vpn::refresh_due(&s).await;}});
            // The main window is built here, not from tauri.conf.json:
            // on Windows the WebView2 data folder must follow the
            // interactive session user when the process token belongs
            // to another account (run-as-admin, issue #8). The values
            // below mirror the old tauri.conf.json window one-to-one.
            let window_builder = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("zapret2")
            .visible(!is_autostart)
            .inner_size(1050.0, 760.0)
            .min_inner_size(850.0, 620.0)
            .resizable(true)
            .center()
            .decorations(false)
            .additional_browser_args(ADDITIONAL_BROWSER_ARGS);
            #[cfg(windows)]
            let window_builder =
                match crate::platform::webview_data_dir::session_user_data_dir() {
                    Some(dir) => {
                        if let crate::svc_client::SupervisorBackend::Local(s) = &*app
                            .state::<crate::commands::AppState>()
                            .backend
                            .read()
                        {
                            s.log(
                                "info",
                                &format!(
                                    "Папка данных WebView2 перенаправлена на пользователя сессии: {}",
                                    dir.display()
                                ),
                            );
                        }
                        window_builder.data_directory(dir)
                    }
                    None => window_builder,
                };
            let window = window_builder.build()?;
            #[cfg(windows)]
            {
                window.with_webview(|wv| unsafe {
                    use windows_core::Interface;
                    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings4;
                    if let Ok(settings)=wv.controller().CoreWebView2().and_then(|v|v.Settings()).and_then(|v|v.cast::<ICoreWebView2Settings4>()) {let _=settings.SetIsGeneralAutofillEnabled(false);let _=settings.SetIsPasswordAutosaveEnabled(false);}
                })?;
                gui_instance::track_minimize(&window);
                if is_autostart {
                    gui_instance::set_view_visible(window.as_ref(), false)?;
                }
            }
            activation.ready(&window);

            // One-shot repair for the 1.2.1 -> 1.3.0 transition: that
            // upgrade ran under the old app's defective restore, which
            // never carried the live *-user.txt files into the new
            // bin/lists. Rescue them from the backup slot (the old tree,
            // still on disk) before anything reads or writes the lists
            // — the supervisor resolves its hostlist paths from the
            // working lists directory on first engine use. Synchronous
            // and best-effort:
            // a couple of directory reads, errors only logged.
            crate::platform::updater::rescue_user_lists_at_startup();

            let handle = app.handle().clone();
            // If a svc instance is already running (e.g. the GUI was restarted
            // while the bypass stayed up), attach to it instead of the local
            // engine. The Telegram bridge follows: it runs inside the svc.
            // A stale running svc (older binary, e.g. after a manual zip
            // upgrade) is restarted once inside the attach; no svc is ever
            // spawned here — that is the Start button's job.
            {
                let app_state = handle.state::<crate::commands::AppState>();
                let backend = app_state.backend.clone();
                let tgproxy_backend = app_state.tgproxy.clone();
                let exit_started = app_state.exit_started.clone();
                let start_gate = app_state.start_gate.clone();
                let local_supervisor = supervisor.clone();
                let handle_clone = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let _start_guard = start_gate.write().await;
                    if exit_started.load(std::sync::atomic::Ordering::SeqCst) {
                        return;
                    }
                    match crate::svc_client::attach_to_running_svc(
                        std::time::Duration::from_secs(10),
                    )
                    .await
                    {
                        Ok(Some(client)) => {
                            if exit_started.load(std::sync::atomic::Ordering::SeqCst) {
                                return;
                            }
                            *backend.write() =
                                crate::svc_client::SupervisorBackend::Remote(client.clone());
                            // The bridge follows into the svc; stop any
                            // in-process copy first so two never coexist.
                            let old_tgproxy = tgproxy_backend.read().clone();
                            old_tgproxy.stop_local_for_migration().await;
                            *tgproxy_backend.write() =
                                crate::svc_client::TgproxyBackend::Remote(client);
                            // Re-check the local copy: the 3s bridge
                            // autostart may have fired while a svc restart
                            // was in flight.
                            old_tgproxy.stop_local_for_migration().await;
                            // A slow restart may have let the 3s bridge
                            // autostart take the port locally; the fresh
                            // svc's one-shot autostart then either takes
                            // a fallback port or fails outright. If the
                            // bridge is enabled but not running in the
                            // svc, start it there (best-effort; a
                            // running bridge is left alone).
                            if crate::platform::settings::settings_snapshot().tgproxy_enabled {
                                let tgproxy = tgproxy_backend.read().clone();
                                if matches!(tgproxy.get_status().await.map(|s| s.state),
                                    Ok(crate::engine::SupervisorState::Stopped | crate::engine::SupervisorState::Error)) {
                                    if let Err(e) = tgproxy.start().await {
                                        eprintln!(
                                            "svc attach: failed to start Telegram bridge in svc: {e}"
                                        );
                                    }
                                }
                            }
                            crate::svc_client::SvcClient::ensure_event_forwarder(&handle_clone);
                        }
                        Ok(None) => {}
                        Err(e) => {
                            eprintln!("svc attach at startup failed: {e}");
                            // Persist to the GUI log as well: on a desktop
                            // launch stderr is invisible, and this is the
                            // only trace of a failed attach (issue #9: the
                            // failure used to be fully silent).
                            if let crate::svc_client::SupervisorBackend::Local(s) =
                                &*backend.read()
                            {
                                s.log(
                                    "error",
                                    &format!(
                                        "Не удалось подключиться к службе zapret2-svc: {e}"
                                    ),
                                );
                            }
                        }
                    }
                    // Block classifier dead-man (§4.3): if the previous GUI
                    // died mid-classification, the engine may still be
                    // stopped. Runs here, AFTER the attach probe above, in
                    // the same task — never on a timer. A stale-svc restart
                    // takes 1-3 s (up to ~50 s worst case), so a fixed
                    // delay could fire mid-restart: restore would snapshot
                    // the still-Local backend and start the engine locally,
                    // and the later flip to Remote would orphan it (no
                    // Drop, no stop-on-migration for the engine). After the
                    // probe the backend is final with respect to this
                    // probe, whichever way it went — Remote, still
                    // Local, or errored.
                    // Only the engine owner runs the guard: the service when
                    // one is attached, the local supervisor otherwise. The
                    // persisted pause is restored only by that owner. Runs
                    // before the classifier dead-man restore so a restored
                    // start is still blocked while an exit node is active.
                    let backend_after = backend.read().clone();
                    if matches!(
                        backend_after,
                        crate::svc_client::SupervisorBackend::Local(_)
                    ) {
                        local_supervisor.spawn_exit_guard(true);
                    }
                    crate::commands::restore_classifier_session_at_startup(backend.clone(), restored)
                        .await;
                });
            }
            let sink: Arc<dyn crate::engine::EventSink> =
                Arc::new(crate::engine::TauriSink::new(handle.clone()));
            supervisor.set_event_sink(sink.clone());
            // Tailscale managed settings + daily update check (24h interval).
            tauri::async_runtime::spawn(async {
                crate::tailscale::update::auto_check_if_due().await;
            });
            tgproxy.set_event_sink(sink);

            // If the Telegram proxy was left enabled, restore it (best-effort).
            // Runs after the attach probe above, so it lands in the svc when
            // one is running.
            let tgproxy_auto = handle
                .state::<crate::commands::AppState>()
                .tgproxy
                .clone();
            let start_gate = handle
                .state::<crate::commands::AppState>()
                .start_gate
                .clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                let _start_guard = start_gate.read().await;
                if handle
                    .state::<crate::commands::AppState>()
                    .exit_started
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    return;
                }
                let enabled = crate::platform::settings::settings_snapshot().tgproxy_enabled;
                if enabled {
                    // Drop the parking_lot guard before .await: the guard is
                    // not Send, and spawn requires a Send future.
                    let tgproxy = tgproxy_auto.read().clone();
                    if let Err(e) = tgproxy.start().await {
                        eprintln!("Warning: Failed to auto-start Telegram proxy: {}", e);
                    }
                }
            });

            // If started via Windows autostart with --minimized or --autostart
            if is_autostart {
                let app_auto = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    // Small delay to allow Windows network adapters to finish DHCP/gateway connection
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    if let Err(e) = commands::autostart_if_idle(&app_auto).await {
                        eprintln!("Warning: Failed to auto-start bypass on boot: {}", e);
                    }
                });
            }

            // Build System Tray Menu
            let tray_menu = build_tray_menu(app.handle(), false, &exit_node_options(None))?;

            let icon = match app.default_window_icon().cloned() {
                Some(i) => i,
                None => tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png")).expect("Failed to load embedded tray icon"),
            };

            let icon = tauri::image::Image::new_owned(icon.rgba().to_vec(), icon.width(), icon.height());
            let tray = TrayIconBuilder::new()
                .menu(&tray_menu)
                .icon(icon.clone())
                .tooltip("zapret2")
                .show_menu_on_left_click(false)
                .on_menu_event(move |app_h, event| {
                    let id = event.id.as_ref();
                    match id {
                        "toggle" => {
                            if let Some(window) = app_h.get_webview_window("main") {
                                gui_instance::toggle(&window);
                            }
                        }
                        "start" => {
                            let h = app_h.clone();
                            tokio::spawn(async move {
                                let _ = commands::start_supervisor(None, None, None, h.state(), h.clone()).await;
                            });
                        }
                        "stop" => {
                            let h = app_h.clone();
                            tokio::spawn(async move {
                                let _ = commands::stop_supervisor(h.state(), None).await;
                            });
                        }
                        "quit" => {
                            let h = app_h.clone();
                            tokio::spawn(async move {
                                // Explicit Quit fully stops everything: in-process
                                // components, then the svc (which owns the engine +
                                // bridge once attached) stops both and terminates
                                // itself. The X button only hides to tray.
                                if let Err(e) = commands::graceful_exit(&h).await {
                                    eprintln!("Quit teardown failed: {e}");
                                    if let Some(window) = h.get_webview_window("main") {
                                        gui_instance::show(&window);
                                    }
                                    h.dialog()
                                        .message(format!(
                                            "Движок или драйвер не удалось остановить полностью.\n\n{e}"
                                        ))
                                        .title("Не удалось завершить программу")
                                        .show(|_| {});
                                }
                            });
                        }
                        _ if id.starts_with(EXIT_NODE_PREFIX) => {
                            let node = id
                                .strip_prefix(EXIT_NODE_PREFIX)
                                .filter(|s| !s.is_empty())
                                .map(|s| s.to_string());
                            let h = app_h.clone();
                            tokio::spawn(async move {
                                let backend = h.state::<AppState>().backend.read().clone();
                                if let Err(e) = commands::apply_exit_node(&backend, node).await {
                                    eprintln!("Exit node switch failed: {e}");
                                    h.dialog()
                                        .message(format!(
                                            "Не удалось переключить exit-node Tailscale.\n\n{e}"
                                        ))
                                        .title("Exit-node")
                                        .show(|_| {});
                                }
                            });
                        }
                        _ => {}
                    }
                })
                .on_tray_icon_event(|tray, event| {
                    match event {
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                        | TrayIconEvent::DoubleClick {
                            button: MouseButton::Left,
                            ..
                        } => {
                            let app = tray.app_handle();
                            if let Some(window) = app.get_webview_window("main") {
                                gui_instance::toggle(&window);
                            }
                        }
                        _ => {}
                    }
                })
                .build(app)?;

            // Tray indicator so the exit-node pause is visible with the window closed,
            // and the Exit-node submenu follows Tailscale peers / selection.
            let _tray = tray.clone();
            let guard_tray = tray;
            let guard_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut last_tooltip = String::new();
                let mut last_color = None;
                let mut exit_state: Option<String> = None;
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    let backend = guard_app.state::<AppState>().backend.read().clone();
                    let (status, _) = backend.status_with_freshness().await;
                    let paused = status.exit_guard.paused || status.exit_guard.resume_pending;
                    let mut color = None;
                    let tooltip = if paused {
                        "zapret2 — пауза: активен exit-node Tailscale".to_string()
                    } else if status.pid.is_none() {
                        "zapret2 — остановлен".to_string()
                    } else {
                        let report = guard_app.state::<AppState>().diagnostics.get_report();
                        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                        use crate::engine::probes::ProbeStatus;
                        let pair = [&report.youtube, &report.discord];
                        if pair.iter().all(|m| now.saturating_sub(m.last_checked_epoch)<=120 && m.status!=ProbeStatus::Checking) {
                            color = Some(if pair.iter().any(|m| m.status==ProbeStatus::Blocked) {
                                [246u8,85,96,255]
                            } else if pair.iter().any(|m| m.status==ProbeStatus::Degraded) {
                                [249,179,50,255]
                            } else { [46,212,143,255] });
                        }
                        let label = |m: &crate::engine::probes::ProbeMetric| {
                            if now.saturating_sub(m.last_checked_epoch)>120 { return "—".to_owned(); }
                            match m.status {
                                crate::engine::probes::ProbeStatus::Operational => format!("{} ms", m.latency_ms.unwrap_or_default()),
                                crate::engine::probes::ProbeStatus::Degraded => "медленно".to_string(),
                                crate::engine::probes::ProbeStatus::Blocked => "нет ответа".to_string(),
                                _ => "—".to_string(),
                            }
                        };
                        format!("zapret2 · YouTube {} · Discord {}",label(&report.youtube),label(&report.discord))
                    };
                    if color != last_color {
                        let (w,h) = (icon.width() as usize,icon.height() as usize);
                        let mut pixels = icon.rgba().to_vec();
                        if let Some(rgba) = color {
                            let radius = w.min(h)/5;
                            for y in h-2*radius..h {
                                for x in w-2*radius..w {
                                    let dist = x.abs_diff(w-radius).pow(2)+y.abs_diff(h-radius).pow(2);
                                    if dist <= radius*radius {
                                        let offset=4*(y*w+x);
                                        pixels[offset..offset+4].copy_from_slice(&rgba);
                                    }
                                }
                            }
                        }
                        let badge = tauri::image::Image::new_owned(pixels,w as u32,h as u32);
                        if guard_tray.set_icon(Some(badge)).is_ok(){last_color=color}
                    }
                    if last_tooltip != tooltip && guard_tray.set_tooltip(Some(tooltip.as_str())).is_ok() {
                        last_tooltip = tooltip;
                    }
                    let raw = if crate::tailscale::cli::is_installed() {
                        crate::tailscale::cli::status_json().await.ok()
                    } else {
                        None
                    };
                    let options = exit_node_options(raw.as_ref());
                    let key = exit_menu_key(&options, paused);
                    if exit_state.as_deref() != Some(key.as_str()) {
                        if let Ok(menu) = build_tray_menu(&guard_app, paused, &options) {
                            let _ = guard_tray.set_menu(Some(menu));
                            exit_state = Some(key);
                        }
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            network::get_network_context,
            network::set_network_preferences,
            network::remember_network_selection,
            commands::get_system_status,
            commands::get_supervisor_status,
            commands::get_tailscale_status,
            vpn::exit_diagnostics,
            commands::tailscale_up,
            commands::tailscale_down,
            commands::tailscale_logout,
            commands::tailscale_apply_prefs,
            commands::tailscale_set_exit_node,
            commands::open_tailscale_client,
            commands::open_external_url,
            commands::tailscale_login_with_key,
    commands::get_tailscale_update_status,
    commands::set_tailscale_auto_update,
    commands::check_tailscale_update,
    commands::install_tailscale_update,
            commands::list_strategies,
            commands::compatible_duos,
            commands::start_supervisor,
            commands::stop_supervisor,
            commands::get_probe_metrics,
            commands::refresh_probes,
            commands::set_log_stream_active,
            commands::get_logs,
            commands::clear_logs,
            commands::relaunch_elevated,
            commands::kill_stray_processes,
            commands::scan_conflicts,
            commands::resolve_conflicts,
            commands::check_windivert_driver,
            commands::repair_windivert_driver,
            commands::save_custom_profile,
            commands::delete_custom_profile,
            commands::parse_args_string,
            commands::get_autostart_status,
            commands::set_autostart_status,
            commands::exit_app,
            commands::list_domain_files,
            commands::read_domain_list,
            commands::add_domain_to_list,
            commands::remove_domain_from_list,
            commands::remove_auto_domain,
            commands::flush_dns_cache,
            commands::open_lists_folder,
            commands::reveal_lists_folder,
            commands::open_logs_folder,
            commands::get_log_file_path,
            commands::ping_custom_target,
            commands::probe_strategy,
            commands::finalist_diagnostics,
            commands::check_media,
            commands::cancel_media,
            commands::probe_strategy_screen,
            commands::classify_target,
            commands::cancel_classify_target,
            commands::take_classifier_restored,
            commands::get_app_settings,
            commands::save_app_settings,
            commands::set_notifications_enabled,
            commands::set_watchdog_enabled,
            commands::set_auto_hostlist_enabled,
            commands::set_engine_debug,
            commands::set_monkey_driver_enabled,
            commands::set_quic_to_tcp_enabled,
            commands::set_watchdog_interval,
            commands::set_accent_color,
            commands::list_transports,
            commands::get_active_transport,
            commands::set_active_transport,
            commands::set_transport_config,
            commands::validate_transport_config,
            commands::export_diagnostics_bundle,
            commands::set_split_tunnel_mode,
            commands::run_auto_doctor,
            commands::get_dns_status,
            dns_check::check_resolver,
            dns_check::cancel_resolver_check,
            warp::warp_client,
            vpn::vpn_open_happ,
            vpn::vpn_telegram,
            vpn::vpn_status,
            vpn::vpn_import,
            vpn::vpn_connect,
            vpn::vpn_stop,
            vpn::vpn_ping,
            vpn::vpn_cancel_scan,
            vpn::vpn_manage,
            vpn::vpn_diagnostics,
            vpn::vpn_traffic,
            vpn::vpn_totals,
            vpn::vpn_processes,
            vpn::vpn_remove,
            smart_route::smart_start,
            smart_route::smart_status,
            smart_route::smart_stop,
            warp_usque::warp_usque_status,
            warp_usque::warp_usque_register,
            warp_usque::warp_usque_select_account,
            warp_usque::warp_usque_team_login,
            warp_usque::warp_usque_team_register,
            warp_usque::warp_usque_reset_account,
            warp_usque::warp_usque_enroll,
            warp_usque::warp_usque_set_mode,
            warp_usque::warp_usque_set_ports,
            warp_usque::warp_usque_start,
            warp_usque::warp_usque_stop,
            warp_usque::warp_usque_refresh_trace,
            commands::set_system_dns,
            commands::add_custom_dns,
            commands::remove_custom_dns,
            commands::list_running_apps,
            commands::get_app_split_config,
            commands::set_app_split_config,
            commands::get_split_dns_domains,
            commands::add_split_dns_domain,
            commands::remove_split_dns_domain,
            commands::get_smart_hosts_status,
            commands::enable_smart_hosts,
            commands::disable_smart_hosts,
            commands::refresh_smart_hosts,
            commands::set_smart_hosts_sources,
            commands::set_smart_hosts_adblock,
            commands::maybe_refresh_smart_hosts,
            commands::set_youtube_throttle_enabled,
            commands::run_youtube_throttle_check,
            commands::set_youtube_asset_healing_enabled,
            commands::run_youtube_asset_check,
            commands::get_tgproxy_status,
            commands::start_tgproxy,
            commands::stop_tgproxy,
            commands::set_tgproxy_config,
            commands::regenerate_tgproxy_secret,
            commands::set_tgproxy_mode,
            commands::set_tgproxy_routes,
            commands::test_tgproxy_connection,
            commands::set_tgproxy_lan,
            commands::benchmark_youtube_speed,
            commands::sync_remote_lists,
            commands::check_for_updates,
            commands::download_update,
            commands::cancel_update_download,
            commands::install_update,
            commands::get_sidecar_statuses,
            commands::get_update_prefs,
            commands::set_auto_update_enabled,
            commands::window_minimize,
            commands::window_toggle_maximize,
            commands::window_start_dragging,
            commands::window_close,
        ])
        .run(tauri::generate_context!())
        .expect("Error while running zapret2 Tauri supervisor application");
}

#[cfg(test)]
mod tray_tests {
    use super::*;
    use crate::tailscale::types::RawStatus;

    fn status(json: &str) -> RawStatus {
        serde_json::from_str(json).expect("status json")
    }

    const PEERS: &str = r#"{
        "BackendState": "Running",
        "Peer": {
            "a": {"ID": "node-b", "HostName": "ru", "DNSName": "ru.tail.ts.net.", "TailscaleIPs": ["100.90.141.64"], "Online": true, "ExitNodeOption": true},
            "b": {"ID": "node-a", "HostName": "fn", "DNSName": "fn.tail.ts.net.", "TailscaleIPs": ["100.108.42.45"], "Online": false, "ExitNodeOption": true},
            "c": {"ID": "node-c", "HostName": "laptop", "DNSName": "laptop.tail.ts.net.", "TailscaleIPs": ["100.1.1.1"], "Online": true, "ExitNodeOption": false}
        }
    }"#;

    #[test]
    fn tray_exit_options_lists_active_and_marks_selection() {
        let options = exit_node_options(None);
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].id, "exitnode:none");
        assert!(options[0].checked && !options[0].enabled);
        let stopped = status(r#"{"BackendState":"NeedsLogin"}"#);
        assert!(!exit_node_options(Some(&stopped))[0].enabled);

        let raw = status(PEERS);
        let options = exit_node_options(Some(&raw));
        assert!(options.iter().all(|o| o.enabled));
        assert_eq!(
            options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            vec!["exitnode:none", "exitnode:node-a", "exitnode:node-b"]
        );
        assert_eq!(options[1].label, "fn (не в сети)");
        assert!(options[0].checked && !options[1].checked && !options[2].checked);

        let active = status(
            r#"{"BackendState":"Running","ExitNodeStatus":{"ID":"node-b","Online":true,"TailscaleIPs":["100.90.141.64/32"]},"Peer":{
                "a": {"ID": "node-b", "HostName": "ru", "DNSName": "ru.tail.ts.net.", "TailscaleIPs": ["100.90.141.64"], "Online": true, "ExitNodeOption": true}
            }}"#,
        );
        let options = exit_node_options(Some(&active));
        assert!(!options[0].checked);
        assert!(options[1].checked);
        assert_ne!(exit_menu_key(&options, false), exit_menu_key(&options, true));
    }
}
