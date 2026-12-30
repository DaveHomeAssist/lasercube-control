//! The Laser Live window, tray / menu bar and lifecycle (plan sections 1.4-1.6,
//! 2.4-2.6). Windows and macOS only.
//!
//! Rules this file keeps (plan 5.2):
//! - The webview loads `http://127.0.0.1:{port}/` only after `/api/state`
//!   reports the requested DISARMED mode. Navigation away from that origin is refused.
//! - Close / hide / Alt+F4 / Cmd+W hide the window and leave the engine up,
//!   but only after a hard `POST /api/disarm` has confirmed DISARMED when the
//!   output was not already DISARMED.
//! - Quit (tray, Cmd+Q) closes the supervisor's stdin and waits for it; it
//!   never kills the supervisor and never restarts it.
//! - The shell never sends a heartbeat, never arms, never touches USB or
//!   PAUSE.json.

use crate::engine::{self, Engine, Options};
use crate::http;
use crate::policy::{self, EngineState, HideAction, Output, PanelAsk, TrayLook};
use crate::save::{self, SaveAsk};
use crate::session_end::{self, Shared};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

pub const APP_NAME: &str = "Laser Live";
const POLL_EVERY: Duration = Duration::from_millis(250);
const HIDE_CONFIRM_WAIT: Duration = Duration::from_secs(2);

const LOADING_HTML: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>Laser Live</title>
<style>html,body{height:100%;margin:0;overflow:hidden;background:#0d1117;color:#e6edf3;
font:16px -apple-system,Segoe UI,sans-serif;display:flex;align-items:center;justify-content:center}
p{opacity:.85}</style></head><body><div><h1>Laser Live</h1>
<p>Starting the LaserCube engine (simulator, DISARMED)&hellip;</p></div></body></html>"#;

#[derive(Debug)]
enum UserEvent {
    Ready(Result<(), String>),
    Poll(u16, Option<EngineState>),
    Switched(Result<(u16, bool), String>),
    Menu(MenuEvent),
    /// The page asked to pop a panel out, or to put it back.
    Panel(PanelAsk),
    /// The page has a finished file for the operator to put somewhere.
    Save(SaveAsk),
    Saved(u64, Result<Option<std::path::PathBuf>, String>),
    HideDone(Result<(), String>),
    BlackoutDone(Result<(), String>),
    Stopped(Option<i32>),
}

/// A panel popped out into its own window (T242, T269). It shows one panel of
/// the same page and sends no heartbeat; the safety bar stays in the main
/// window. The webview is declared first so it drops before its window.
struct PopOut {
    panel: &'static str,
    _webview: WebView,
    window: Window,
}

fn panel_ipc(proxy: &EventLoopProxy<UserEvent>) -> impl Fn(wry::http::Request<String>) + 'static {
    let proxy = proxy.clone();
    move |req| {
        if let Some(ask) = policy::panel_ask(req.body()) {
            let _ = proxy.send_event(UserEvent::Panel(ask));
        }
    }
}

/// The main page may also ask to save a file (T287). Panels may not.
fn main_ipc(proxy: &EventLoopProxy<UserEvent>) -> impl Fn(wry::http::Request<String>) + 'static {
    let panels = panel_ipc(proxy);
    let proxy = proxy.clone();
    move |req| match save::save_ask(req.body()) {
        Some(ask) => {
            let _ = proxy.send_event(UserEvent::Save(ask));
        }
        None => panels(req),
    }
}

/// Ask where the file goes, then write it. The window opens from here, as macOS
/// needs, and the waiting and writing happen on another thread, so tray, state
/// polling and Disarm keep working. On Windows the save window has no parent:
/// the console stays usable beside it, Blackout included.
fn save_file(ask: SaveAsk, proxy: &EventLoopProxy<UserEvent>) {
    let what = if ask.kind == "ild" { "ILDA file" } else { "Laser Live clip" };
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Export clip")
        .set_file_name(&ask.name)
        .add_filter(what, &[ask.kind])
        .save_file();
    let p = proxy.clone();
    std::thread::spawn(move || {
        let result = match save::wait_for(Box::pin(picked)) {
            Some(file) => save::write_to(file.path(), &ask).map(Some),
            None => Ok(None),
        };
        let _ = p.send_event(UserEvent::Saved(ask.id, result));
    });
}

fn open_panel(
    panel: &'static str,
    origin: &str,
    context: &mut WebContext,
    target: &EventLoopWindowTarget<UserEvent>,
    proxy: &EventLoopProxy<UserEvent>,
) -> Result<PopOut, String> {
    let (_, name, size) = policy::PANELS.into_iter().find(|p| p.0 == panel).ok_or("unknown panel")?;
    let min = (320.0, 200.0);
    let window = WindowBuilder::new()
        .with_title(format!("{name} - Laser Live"))
        .with_inner_size(LogicalSize::new(size.0, size.1))
        .with_min_inner_size(LogicalSize::new(min.0, min.1))
        .build(target)
        .map_err(|e| e.to_string())?;
    let nav_origin = origin.to_string();
    let webview = WebViewBuilder::new_with_web_context(context)
        .with_url(format!("{origin}/#pop={panel}"))
        .with_hotkeys_zoom(false)
        .with_devtools(cfg!(debug_assertions))
        .with_navigation_handler(move |url: String| policy::allowed_url(&nav_origin, &url))
        .with_new_window_req_handler(|_url, _features| NewWindowResponse::Deny)
        .with_ipc_handler(panel_ipc(proxy))
        .build(&window)
        .map_err(|e| e.to_string())?;
    Ok(PopOut {
        panel,
        _webview: webview,
        window,
    })
}

/// Tell the main page which panels are out, so it frees or refills the space.
fn tell_page(webview: &WebView, panel: &str, out: bool) {
    let _ = webview.evaluate_script(&format!(
        "window.LCPanels && LCPanels.setOut('{panel}', {out})"
    ));
}

struct Ids {
    show: tray_icon::menu::MenuId,
    hide: Vec<tray_icon::menu::MenuId>,
    blackout: tray_icon::menu::MenuId,
    quit: Vec<tray_icon::menu::MenuId>,
}

struct Tray {
    icon: TrayIcon,
    status: MenuItem,
    look: Option<(TrayLook, bool)>,
}

fn dialog(level: rfd::MessageLevel, title: &str, body: &str) {
    let _ = rfd::MessageDialog::new()
        .set_level(level)
        .set_title(title)
        .set_description(body)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

fn icon(look: TrayLook) -> Option<Icon> {
    Icon::from_rgba(policy::tray_rgba(look), 32, 32).ok()
}

/// Full stop (hard blackout + DISARM), then poll until DISARMED (or give up).
fn disarm_and_confirm(port: u16) -> Result<(), String> {
    let r = http::post_disarm(port, Duration::from_secs(2))
        .map_err(|e| format!("BLACKOUT request failed: {e}"))?;
    if r.status != 200 {
        return Err(format!("BLACKOUT refused (HTTP {})", r.status));
    }
    let deadline = Instant::now() + HIDE_CONFIRM_WAIT;
    loop {
        let s = http::get_state(port, Duration::from_millis(500))
            .ok()
            .and_then(|r| policy::parse_state(&r.body));
        if s.is_some_and(|s| s.output == Output::Disarmed) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("output did not report DISARMED after BLACKOUT".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn web_data_dir() -> Option<std::path::PathBuf> {
    if cfg!(windows) {
        // WebView2 would otherwise try to write next to the exe.
        std::env::var_os("LOCALAPPDATA").map(|a| {
            std::path::PathBuf::from(a)
                .join("LaserCubeControl")
                .join("WebView2")
        })
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn set_dock(target: &EventLoopWindowTarget<UserEvent>, visible: bool) {
    use tao::platform::macos::{ActivationPolicy, EventLoopWindowTargetExtMacOS};
    target.set_activation_policy_at_runtime(if visible {
        ActivationPolicy::Regular
    } else {
        ActivationPolicy::Accessory
    });
}

#[cfg(not(target_os = "macos"))]
fn set_dock(_target: &EventLoopWindowTarget<UserEvent>, _visible: bool) {}

fn show_window(window: &Window, target: &EventLoopWindowTarget<UserEvent>) {
    set_dock(target, true);
    window.set_visible(true);
    window.set_minimized(false);
    window.set_focus();
}

fn hide_window(window: &Window, target: &EventLoopWindowTarget<UserEvent>) {
    window.set_visible(false);
    set_dock(target, false);
}

/// The macOS app menu: Quit goes through our own shutdown (not
/// `terminate:`), Cmd+W hides, and the Edit menu makes copy/paste work in
/// the webview.
#[cfg(target_os = "macos")]
fn app_menu(ids: &mut Ids) -> Menu {
    use tray_icon::menu::accelerator::Accelerator;
    use tray_icon::menu::Submenu;
    let quit = MenuItem::with_id(
        "app-quit",
        "Quit Laser Live",
        true,
        "CmdOrCtrl+Q".parse::<Accelerator>().ok(),
    );
    let hide = MenuItem::with_id(
        "app-hide",
        "Hide Window",
        true,
        "CmdOrCtrl+W".parse::<Accelerator>().ok(),
    );
    ids.quit.push(quit.id().clone());
    ids.hide.push(hide.id().clone());
    let app = Submenu::with_items(
        APP_NAME,
        true,
        &[
            &PredefinedMenuItem::about(Some("About Laser Live"), None),
            &PredefinedMenuItem::separator(),
            &hide,
            &PredefinedMenuItem::separator(),
            &quit,
        ],
    )
    .expect("app menu");
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    )
    .expect("edit menu");
    let menu = Menu::new();
    let _ = menu.append(&app);
    let _ = menu.append(&edit);
    let mode = Submenu::with_items("Source", true, &[
        &MenuItem::with_id("mode-sim", "Simulator…", true, None),
        &MenuItem::with_id("mode-usb", "Hardware USB…", true, None),
    ]).expect("source menu");
    menu.append(&mode).expect("install source menu");
    menu
}

fn build_tray(ids: &mut Ids) -> Option<Tray> {
    let status = MenuItem::new(policy::tray_text(TrayLook::NoAnswer, false), false, None);
    let show = MenuItem::with_id("tray-show", "Show Laser Live", true, None);
    let hide = MenuItem::with_id("tray-hide", "Hide Window", true, None);
    let blackout = MenuItem::with_id("tray-blackout", "Disarm (laser off)", true, None);
    let quit = MenuItem::with_id(
        "tray-quit",
        "Quit Laser Live (stops the engine)",
        true,
        None,
    );
    ids.show = show.id().clone();
    ids.hide.push(hide.id().clone());
    ids.blackout = blackout.id().clone();
    ids.quit.push(quit.id().clone());
    let menu = Menu::with_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &show,
        &hide,
        &PredefinedMenuItem::separator(),
        &blackout,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .ok()?;
    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(policy::tray_text(TrayLook::NoAnswer, false))
        .with_icon(icon(TrayLook::NoAnswer)?)
        .build()
        .ok()?;
    Some(Tray {
        icon,
        status,
        look: None,
    })
}

fn start_poller(
    active: Arc<std::sync::atomic::AtomicU16>,
    shared: Shared,
    quitting: Arc<AtomicBool>,
    proxy: EventLoopProxy<UserEvent>,
) {
    std::thread::Builder::new()
        .name("state-poll".into())
        .spawn(move || loop {
            let port = active.load(Ordering::SeqCst);
            let state = http::get_state(port, Duration::from_millis(800))
                .ok()
                .filter(|r| r.status == 200)
                .and_then(|r| policy::parse_state(&r.body));
            if proxy.send_event(UserEvent::Poll(port, state)).is_err() {
                return;
            }
            if !quitting.load(Ordering::SeqCst) {
                // try_lock: never stall behind a Quit that is waiting on the supervisor.
                let exited = shared
                    .try_lock()
                    .ok()
                    .and_then(|mut g| g.as_mut().and_then(|e| e.try_exit()));
                if let Some(code) = exited {
                    let _ = proxy.send_event(UserEvent::Stopped(Some(code.unwrap_or(-1))));
                    return;
                }
            }
            std::thread::sleep(POLL_EVERY);
        })
        .expect("poll thread");
}

pub fn run(opts: Options) -> i32 {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    {
        // Mutex: the handler must be Sync, and EventLoopProxy is not on every platform.
        let proxy = std::sync::Mutex::new(proxy.clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if let Ok(p) = proxy.lock() {
                let _ = p.send_event(UserEvent::Menu(e));
            }
        })));
    }

    // Show how the last session ended if it ended badly (logoff or a kill
    // can leave no one to show the PRESS E-STOP dialog at the time).
    let record_path = engine::log_dir().join("last-exit.json");
    if let Some(rec) = engine::read_exit_record(&record_path) {
        if let Some(code) = serde_json::from_str::<serde_json::Value>(&rec)
            .ok()
            .and_then(|v| v["exit"].as_i64())
        {
            if code != 0 {
                if let Some((title, body)) = policy::exit_message(Some(code as i32)) {
                    dialog(
                        rfd::MessageLevel::Warning,
                        &format!("Last session: {title}"),
                        &body,
                    );
                }
            }
        }
    }

    // Single instance (plan 4.1): something already answering on the port is
    // not ours. Show it, offer BLACKOUT, never spawn a second supervisor and
    // never stop the stranger on Quit.
    let foreign = http::port_answers(opts.port);
    let quitting = Arc::new(AtomicBool::new(false));
    let shared: Option<Shared> = if foreign {
        let _ = proxy.send_event(UserEvent::Ready(Ok(())));
        None
    } else {
        match Engine::spawn(opts.clone()) {
            Ok(engine) => {
                let shared = session_end::install(engine);
                let s = shared.clone();
                let p = proxy.clone();
                let port = opts.port;
                std::thread::spawn(move || {
                    let res = wait_ready(&s, port, false);
                    let _ = p.send_event(UserEvent::Ready(res));
                });
                Some(shared)
            }
            Err(e) => {
                dialog(
                    rfd::MessageLevel::Error,
                    "Laser Live could not start",
                    &format!("Could not start the LaserCube engine: {e}"),
                );
                return 1;
            }
        }
    };

    let window = WindowBuilder::new()
        .with_title(if foreign {
            "Laser Live (attached to a running engine)"
        } else {
            APP_NAME
        })
        .with_inner_size(LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(LogicalSize::new(960.0, 640.0))
        .build(&event_loop)
        .expect("window");

    // Installed before the webview so the webview is sized below the menu bar.
    #[cfg(windows)]
    let _mode_menu = {
        use tao::platform::windows::WindowExtWindows;
        use tray_icon::menu::Submenu;
        let modes = Submenu::with_items(
            "&Source",
            true,
            &[
                &MenuItem::with_id("mode-sim", "&Simulator...", true, None),
                &MenuItem::with_id("mode-usb", "&Hardware USB...", true, None),
            ],
        )
        .expect("source submenu");
        let menu = Menu::with_items(&[&modes]).expect("window menu");
        // SAFETY: hwnd is the live top-level window owned by this thread.
        unsafe { menu.init_for_hwnd(window.hwnd()) }.expect("install Source menu");
        menu
    };

    let mut web_context = WebContext::new(web_data_dir());
    let active = Arc::new(std::sync::atomic::AtomicU16::new(opts.port));
    let navigation = active.clone();
    let webview: WebView = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_html(LOADING_HTML)
        .with_hotkeys_zoom(false)
        .with_devtools(cfg!(debug_assertions))
        .with_navigation_handler(move |url: String| {
            let origin = format!("http://127.0.0.1:{}", navigation.load(Ordering::SeqCst));
            policy::allowed_url(&origin, &url)
        })
        .with_new_window_req_handler(|_url, _features| NewWindowResponse::Deny)
        .with_initialization_script(save::PAGE_FLAG)
        .with_ipc_handler(main_ipc(&proxy))
        .build(&window)
        .expect("webview");

    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        crate::gui::win::install_session_end_hook(window.hwnd());
    }

    let mut ids = Ids {
        show: "".into(),
        hide: vec![],
        blackout: "".into(),
        quit: vec![],
    };
    #[cfg(target_os = "macos")]
    let _app_menu = {
        let m = app_menu(&mut ids);
        m.init_for_nsapp();
        m
    };
    let mut tray: Option<Tray> = None;
    let mut last: Option<EngineState> = None;
    let mut hiding = false;
    let mut last_min_blackout = Instant::now() - Duration::from_secs(10);
    let mut exit_code = 0;
    let mut pops: Vec<PopOut> = Vec::new();
    let mut switching = false;
    let mut saving = false;
    let mut ready = false;

    event_loop.run(move |event, target, control_flow| {
        let port = active.load(Ordering::SeqCst);
        *control_flow = ControlFlow::Wait;
        let begin_quit = |quitting: &AtomicBool, window: &Window, cause: engine::ShutdownCause| {
            if quitting.swap(true, Ordering::SeqCst) {
                return;
            }
            window.set_visible(false);
            let p = proxy.clone();
            match shared.clone() {
                Some(s) => {
                    std::thread::spawn(move || {
                        let code = s.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|e| e.shutdown(cause, engine::QUIT_WAIT));
                        let _ = p.send_event(UserEvent::Stopped(code));
                    });
                }
                None => {
                    let _ = p.send_event(UserEvent::Stopped(Some(0)));
                }
            }
        };
        let begin_hide = |hiding: &mut bool, last: &Option<EngineState>, window: &Window, target: &EventLoopWindowTarget<UserEvent>| {
            match policy::hide_action(last.as_ref()) {
                HideAction::HideNow => hide_window(window, target),
                HideAction::BlackoutThenHide => {
                    if *hiding {
                        return;
                    }
                    *hiding = true;
                    let p = proxy.clone();
                    std::thread::spawn(move || {
                        let _ = p.send_event(UserEvent::HideDone(disarm_and_confirm(port)));
                    });
                }
            }
        };

        match event {
            Event::NewEvents(StartCause::Init) => {
                // macOS needs the tray created after the loop has started.
                tray = build_tray(&mut ids);
                if !foreign {
                    if let Some(s) = shared.clone() {
                        start_poller(active.clone(), s, quitting.clone(), proxy.clone());
                    }
                } else {
                    start_poller_foreign(port, proxy.clone());
                }
            }
            Event::UserEvent(UserEvent::Ready(res)) => match res {
                Ok(()) => {
                    let _ = webview.load_url(&opts.url());
                    ready = true;
                }
                Err(e) => {
                    dialog(rfd::MessageLevel::Error, "Laser Live could not start the engine", &e);
                    exit_code = 1;
                    begin_quit(&quitting, &window, engine::ShutdownCause::StartupFailure);
                }
            },
            Event::UserEvent(UserEvent::Switched(result)) => {
                switching = false;
                if quitting.load(Ordering::SeqCst) { return; }
                let loaded = result.and_then(|(next, usb)| {
                    active.store(next, Ordering::SeqCst);
                    last = None;
                    let mode = if usb { "Hardware USB" } else { "Simulator" };
                    window.set_title(&format!("Laser Live | {mode}"));
                    webview.load_url(&format!("http://127.0.0.1:{next}/")).map_err(|e| e.to_string())
                });
                if let Err(e) = loaded {
                    exit_code = 1;
                    begin_quit(&quitting, &window, engine::ShutdownCause::ModeChange);
                    dialog(rfd::MessageLevel::Error, "Mode change failed", &e);
                }
            }
            Event::UserEvent(UserEvent::Poll(polled, state)) => {
                if polled != port { return; }
                let look = policy::tray_look(state.as_ref());
                let usb = state.as_ref().is_some_and(|s| s.allow_usb);
                if let Some(t) = tray.as_mut() {
                    if t.look != Some((look, usb)) {
                        let text = policy::tray_text(look, usb);
                        t.status.set_text(&text);
                        let _ = t.icon.set_tooltip(Some(&text));
                        let _ = t.icon.set_icon(icon(look));
                        t.look = Some((look, usb));
                    }
                }
                // Minimized while output is live: black out (detected within one poll).
                if window.is_minimized()
                    && !matches!(state.as_ref().map(|s| s.output), Some(Output::Disarmed))
                    && last_min_blackout.elapsed() > Duration::from_secs(1)
                {
                    last_min_blackout = Instant::now();
                    std::thread::spawn(move || {
                        let _ = http::post_disarm(port, Duration::from_secs(2));
                    });
                }
                last = state;
            }
            Event::UserEvent(UserEvent::Panel(ask)) => match ask {
                // Only beside a visible main window: that is where BLACKOUT and Disarm are.
                PanelAsk::Pop(panel) if window.is_visible() && !quitting.load(Ordering::SeqCst) => {
                    if let Some(p) = pops.iter().find(|p| p.panel == panel) {
                        p.window.set_minimized(false);
                        p.window.set_focus();
                    } else {
                        let origin = format!("http://127.0.0.1:{port}");
                        match open_panel(panel, &origin, &mut web_context, target, &proxy) {
                            Ok(p) => {
                                pops.push(p);
                                tell_page(&webview, panel, true);
                            }
                            Err(e) => dialog(rfd::MessageLevel::Warning, "Could not open the panel window", &e),
                        }
                    }
                }
                PanelAsk::Pop(_) => {}
                PanelAsk::Dock(panel) => {
                    pops.retain(|p| p.panel != panel);
                    tell_page(&webview, panel, false);
                }
            },
            Event::UserEvent(UserEvent::Save(ask)) => {
                if saving {
                    let busy = Err("another save window is still open".into());
                    let _ = webview.evaluate_script(&save::reply(ask.id, &busy));
                } else if !quitting.load(Ordering::SeqCst) {
                    saving = true;
                    save_file(ask, &proxy);
                }
            }
            Event::UserEvent(UserEvent::Saved(id, result)) => {
                saving = false;
                let _ = webview.evaluate_script(&save::reply(id, &result));
            }
            Event::UserEvent(UserEvent::HideDone(res)) => {
                hiding = false;
                match res {
                    Ok(()) => hide_window(&window, target),
                    Err(e) => dialog(
                        rfd::MessageLevel::Warning,
                        "Laser Live stayed open",
                        &format!("The window was not hidden because the output could not be confirmed DISARMED: {e}. Use BLACKOUT or the E-stop."),
                    ),
                }
            }
            Event::UserEvent(UserEvent::BlackoutDone(Err(e))) => {
                dialog(rfd::MessageLevel::Error, "BLACKOUT failed", &format!("{e}. Use the E-stop if the cube may be lit."));
            }
            Event::UserEvent(UserEvent::BlackoutDone(Ok(()))) => {}
            Event::UserEvent(UserEvent::Menu(e)) => {
                if e.id.as_ref() == "mode-sim" || e.id.as_ref() == "mode-usb" {
                    if switching || hiding || !ready || quitting.load(Ordering::SeqCst) { return; }
                    let Some(s) = shared.clone() else {
                        dialog(rfd::MessageLevel::Warning, "Another engine owns this session",
                            "Quit the original Laser Live instance, then quit and reopen this app.");
                        return;
                    };
                    let usb = e.id.as_ref() == "mode-usb";
                    if last.as_ref().is_some_and(|state| state.allow_usb == usb) { return; }
                    if !last.as_ref().is_some_and(|state| policy::ready_for_mode(state, !usb)) {
                        dialog(rfd::MessageLevel::Warning, "Mode unavailable", "Disarm and wait for the engine to report DISARMED.");
                        return;
                    }
                    let lock = if usb {
                        match mode::lock_root() {
                            Ok(root) => Some(root),
                            Err(e) => { dialog(rfd::MessageLevel::Warning, "Hardware unavailable", &e); return; }
                        }
                    } else { None };
                    if !mode::confirm(usb) { return; }
                    switching = true;
                    pops.clear();
                    window.set_title("Laser Live | Switching mode…");
                    let p = proxy.clone();
                    let q = quitting.clone();
                    let next = opts.clone();
                    std::thread::spawn(move || {
                        let result = mode::change(&s, port, next, lock, &q);
                        let _ = p.send_event(UserEvent::Switched(result));
                    });
                    return;
                }
                if e.id == ids.show {
                    show_window(&window, target);
                } else if ids.hide.contains(&e.id) {
                    begin_hide(&mut hiding, &last, &window, target);
                } else if e.id == ids.blackout {
                    let p = proxy.clone();
                    std::thread::spawn(move || {
                        let _ = p.send_event(UserEvent::BlackoutDone(disarm_and_confirm(port)));
                    });
                } else if ids.quit.contains(&e.id) {
                    begin_quit(&quitting, &window, engine::ShutdownCause::QuitMenu);
                }
            }
            Event::UserEvent(UserEvent::Stopped(code)) => {
                let was_quitting = quitting.swap(true, Ordering::SeqCst);
                let msg = if was_quitting && code == Some(0) { None } else { policy::exit_message(code) };
                if let Some((title, body)) = msg {
                    let level = if code == Some(99) { rfd::MessageLevel::Error } else { rfd::MessageLevel::Warning };
                    dialog(level, title, &body);
                }
                if exit_code == 0 {
                    exit_code = code.unwrap_or(1);
                }
                *control_flow = ControlFlow::ExitWithCode(exit_code);
            }
            Event::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. } if window_id != window.id() => {
                // A popped-out panel: closing it docks it. The output is untouched.
                if let Some(i) = pops.iter().position(|p| p.window.id() == window_id) {
                    let p = pops.remove(i);
                    tell_page(&webview, p.panel, false);
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                begin_hide(&mut hiding, &last, &window, target);
            }
            Event::Reopen { .. } => show_window(&window, target),
            Event::LoopDestroyed => {
                // macOS applicationWillTerminate (logout, Dock Quit) lands here too.
                // Close the pipe and give the supervisor the short budget.
                let _ = session_end::stop_fast(engine::ShutdownCause::LoopDestroyed);
            }
            _ => {}
        }
        // No panel window outlives a hidden main window: the safety bar is there.
        if !pops.is_empty() && !window.is_visible() {
            for p in pops.drain(..) {
                tell_page(&webview, p.panel, false);
            }
        }
    })
}

fn start_poller_foreign(port: u16, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || loop {
        let state = http::get_state(port, Duration::from_millis(800))
            .ok()
            .filter(|r| r.status == 200)
            .and_then(|r| policy::parse_state(&r.body));
        if proxy.send_event(UserEvent::Poll(port, state)).is_err() {
            return;
        }
        std::thread::sleep(POLL_EVERY);
    });
}

mod mode;

/// Wait for the requested DISARMED mode without holding the engine lock for long.
fn wait_ready(shared: &Shared, port: u16, usb: bool) -> Result<(), String> {
    let deadline = Instant::now() + engine::READY_WAIT;
    loop {
        let exited = shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
            .and_then(|e| e.try_exit());
        if let Some(code) = exited {
            return Err(format!(
                "The engine exited before it was ready (code {code:?}). See {}.",
                engine::describe_log(&engine::log_dir().join("server.log"))
            ));
        }
        if let Some(s) = http::get_state(port, Duration::from_millis(800))
            .ok()
            .and_then(|r| policy::parse_state(&r.body))
        {
            return if policy::ready_for_mode(&s, usb) {
                Ok(())
            } else {
                Err(format!("The engine came up in an unexpected state: {s:?}"))
            };
        }
        if Instant::now() >= deadline {
            return Err(format!("The engine did not answer on port {port} in time."));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Windows session end (plan 1.6): WM_QUERYENDSESSION allows the logoff and
/// registers a block reason; WM_ENDSESSION closes the supervisor's stdin and
/// waits the short budget so `safe_off` can finish before the OS kills us.
#[cfg(windows)]
pub mod win {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Shutdown::{
        ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy,
    };
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_ENDSESSION, WM_QUERYENDSESSION};

    const SUBCLASS_ID: usize = 0x4c4c_5645; // "LLVE"

    pub fn install_session_end_hook(hwnd: isize) {
        // SAFETY: hwnd is the live top-level window owned by this thread.
        unsafe {
            SetWindowSubclass(hwnd as HWND, Some(subclass_proc), SUBCLASS_ID, 0);
        }
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        match msg {
            WM_QUERYENDSESSION => {
                let reason: Vec<u16> = "Turning laser output off"
                    .encode_utf16()
                    .chain(Some(0))
                    .collect();
                ShutdownBlockReasonCreate(hwnd, reason.as_ptr());
                1
            }
            WM_ENDSESSION => {
                if wparam != 0 {
                    let _ = crate::session_end::stop_fast(crate::engine::ShutdownCause::SessionEnd);
                }
                ShutdownBlockReasonDestroy(hwnd);
                0
            }
            _ => DefSubclassProc(hwnd, msg, wparam, lparam),
        }
    }
}
