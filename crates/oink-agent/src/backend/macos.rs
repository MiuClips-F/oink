//! AppKit is owned by the backend main thread. No WebView is created here.
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use super::Launch;
use crate::api::AgentApi;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSBitmapImageRep, NSCellImagePosition,
    NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSImage, NSStatusBar, NSStatusItem,
};
use objc2_foundation::{NSData, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSSize, NSString};

fn status_icon(look: crate::tray::TrayLook) -> Retained<NSImage> {
    let logical_size = NSSize::new(16.0, 16.0);
    let image = NSImage::initWithSize(NSImage::alloc(), logical_size);
    // Give AppKit independent 1x/2x/3x representations at the same logical size,
    // so moving between displays never scales a low-resolution bitmap.
    for png in crate::tray::mac_images(look) {
        let data = NSData::with_bytes(png);
        let rep = NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &data).expect("embedded tray PNG");
        rep.setSize(logical_size);
        image.addRepresentation(&rep);
    }
    image.setTemplate(true);
    image.setAccessibilityDescription(Some(&NSString::from_str("Oink")));
    image
}

fn status_trio_status_icon(state: &crate::status_icon::StatusIconState, dark: bool) -> Retained<NSImage> {
    let logical_size = NSSize::new(24.0, 24.0);
    let image = NSImage::initWithSize(NSImage::alloc(), logical_size);
    for pixels in [24, 48, 72] {
        let png = crate::status_icon::render_png(pixels, state, dark);
        let data = NSData::with_bytes(&png);
        let rep = NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &data).expect("rendered status icon PNG");
        rep.setSize(logical_size);
        image.addRepresentation(&rep);
    }
    image.setTemplate(false);
    image.setAccessibilityDescription(Some(&NSString::from_str(&state.accessibility_description())));
    image
}

pub(super) fn update_status_icon(view: &crate::device_cards::DeviceCardsView) {
    let view = view.clone();
    on_main(move || {
        MENU.with(|slot| {
            if let Some(menu) = slot.borrow_mut().as_mut() {
                // Keep tracking device-card state for Oink's own features, but
                // the single menu bar item now keeps Status Trio's composite
                // battery/network/volume icon instead of being overwritten by
                // the legacy Oink logo on every card update.
                let _ = menu.presentation.update(&view);
            }
        })
    });
}

// Only a native double-click on this status button opens the main window;
// double-clicking a menu row or another application's window must not do so.
fn status_double_click(event: &NSEvent, button: &objc2_app_kit::NSStatusBarButton) -> bool {
    if !matches!(event.r#type(), NSEventType::LeftMouseDown | NSEventType::LeftMouseUp) || event.clickCount() < 2 {
        return false;
    }
    let Some(window) = button.window() else { return false };
    let point = if event.windowNumber() == window.windowNumber() {
        event.locationInWindow()
    } else if let Some(event_window) = event.window(MainThreadMarker::new().expect("status click on AppKit thread")) {
        window.convertPointFromScreen(event_window.convertPointToScreen(event.locationInWindow()))
    } else {
        return false;
    };
    objc2_foundation::NSPointInRect(button.convertPoint_fromView(point, None), button.bounds())
}

struct LaunchState {
    launch: Launch,
    smoke: bool,
    startup: RefCell<Option<(oink_network::NetworkConfig, crate::instance::InstanceLock)>>,
}

static EXIT: AtomicU8 = AtomicU8::new(0);
static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);

pub(super) fn request_window() {
    let mtm = MainThreadMarker::new().expect("launch request on AppKit thread");
    let app = NSApplication::sharedApplication(mtm);
    // The bundle entry and WebView helper are separate applications. macOS 14+
    // activate() is cooperative: yield the launcher's activation before the
    // helper asks to activate, including when it is already running. A plain
    // IPC ShowWindow does not transfer that permission. The bundle-id form also
    // covers a helper that has not been started yet (public AppKit contract).
    let identifier = NSString::from_str("com.hachiwii.oink.ui");
    let running = objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(&identifier);
    if let Some(helper) = running.firstObject() {
        app.yieldActivationToApplication(&helper);
    } else {
        app.yieldActivationToApplicationWithBundleIdentifier(&identifier);
    }
    if let Err(error) = super::show_ui() {
        // A reopen event can arrive while the startup worker is still preparing
        // IPC. Retain it until attach instead of silently discarding the click.
        SHOW_REQUESTED.store(true, Ordering::Release);
        tracing::info!(%error, "manual window request retained until backend ready");
    }
}
struct Menu {
    status_item: Retained<NSStatusItem>,
    presentation: crate::tray::TrayPresentation,
}
thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
    static TRACKED_MENU: RefCell<Option<Retained<objc2_app_kit::NSMenu>>> = const { RefCell::new(None) };
    static SHOW_AFTER_MENU: Cell<bool> = const { Cell::new(false) };
    static POPUP_PID: Cell<i32> = const { Cell::new(0) };
}

fn status_popover_helper_path() -> Option<std::path::PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let helper = executable
        .parent()?
        .parent()?
        .join("Helpers")
        .join("oink-status-popover");
    helper.is_file().then_some(helper)
}

fn close_status_popover() {
    let pid = POPUP_PID.with(|slot| slot.replace(0));
    if pid > 0 {
        // SAFETY: pid is the direct child spawned by `open_status_popover`;
        // SIGTERM asks that helper to exit and its owner thread reaps it.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

/// Launch Oink's own rendered status popover below the single NSStatusItem.
///
/// The popover is a separate AppKit/SwiftUI process so the backend event loop
/// stays free for screen sharing and device traffic. Snapshots arrive through a
/// private pipe as one JSON object per line. Clicking the status item again (or
/// clicking outside the panel) closes it; the backend remains the only owner
/// of the status item itself.
fn open_status_popover(anchor_x: f64, anchor_top: f64) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let Some(helper) = status_popover_helper_path() else {
        return false;
    };
    crate::status_trio::warm();
    let version = format!(
        "{} ({})",
        option_env!("OINK_RELEASE_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")),
        option_env!("OINK_RELEASE_BUILD").unwrap_or("dev")
    );
    let mut child = match Command::new(&helper)
        .arg("--anchor-x")
        .arg(format!("{anchor_x:.1}"))
        .arg("--anchor-top")
        .arg(format!("{anchor_top:.1}"))
        .arg("--version")
        .arg(&version)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!(%error, "could not launch Oink status popover helper");
            return false;
        }
    };
    let Some(mut input) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    };
    let pid = child.id() as i32;
    POPUP_PID.with(|slot| slot.set(pid));
    std::thread::spawn(move || {
        let mut last_attempt: Option<Instant> = None;
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => {}
            }
            if last_attempt.is_none_or(|time| time.elapsed() >= crate::status_trio::POPOVER_REFRESH_INTERVAL) {
                last_attempt = Some(Instant::now());
                let snapshot = crate::status_trio::live_snapshot_json();
                if writeln!(input, "{snapshot}").and_then(|_| input.flush()).is_err() {
                    break;
                }
            }
            // Reap promptly after the helper dismisses itself; otherwise a
            // fast reopen could briefly observe the old exited child.
            std::thread::sleep(Duration::from_millis(60));
        }
        let _ = child.wait();
        POPUP_PID.with(|slot| {
            if slot.get() == pid {
                slot.set(0);
            }
        });
    });
    true
}

define_class!(
    // SAFETY: NSObject has no subclass invariants; all AppKit access is main-thread-only.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OinkBackendDelegate"]
    #[ivars = LaunchState]
    struct Delegate;
    unsafe impl NSObjectProtocol for Delegate {}
    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _notification: &NSNotification) {
            // The login-item Apple event is only available inside this callback.
            let result = crate::update::presentation::outcome(&oink_foundation::paths::data_dir(),
                option_env!("OINK_RELEASE_BUILD").and_then(|s|s.parse().ok()).unwrap_or(0));
            let show = !self.ivars().smoke && crate::update::presentation::show_main(
                super::shows_on_start(self.ivars().launch, oink_autostart::launched_at_login()), result);
            tracing::info!(launch = ?self.ivars().launch, show, "macOS launch decision");
            if !self.ivars().smoke { self.menu(); }
            let smoke = self.ivars().smoke;
            let startup = self.ivars().startup.borrow_mut().take();
            let (net, lock) = startup.expect("one launch callback");
            // Escaping worker panics terminate the process through the same
            // numeric fatal boundary as main; never leave a status-only shell
            // or race main's return against the fatal capsule commit.
            std::thread::spawn(move || crate::telemetry::fatal_boundary(move || {
                let result = if smoke {
                    crate::host::AgentHost::start_launch_smoke_locked(net, lock)
                } else {
                    crate::host::AgentHost::start_platform_locked(net, lock, crate::host::IpcMode::Required)
                };
                match result {
                    Ok(host) => {
                        if !smoke { super::attach(host.node()); }
                        if smoke {
                            let home = host.node().data_dir().to_path_buf();
                            // FIFO main-queue work follows the Node's registration.
                            // Require a real initial AppKit callback as well as a
                            // completed host startup before packaging can pass.
                            crate::appearance::watch_system_theme(move |_| {
                                if let Err(error) = std::fs::write(home.join("launch-smoke-ready"), b"host and AppKit appearance ready\n") {
                                    tracing::error!(%error, "launch smoke readiness failed");
                                    EXIT.store(1, Ordering::Release);
                                    stop_loop();
                                }
                            });
                        }
                        tracing::info!("backend ready for UI");
                        let requested = SHOW_REQUESTED.swap(false, Ordering::AcqRel);
                        if show || requested { on_main(request_window); }
                        host.block_on(host.node().wait_for_stop());
                        host.shutdown();
                    }
                    Err(error) if error.downcast_ref::<crate::host::StartupTerminated>().is_some() => {}
                    Err(error) if error.downcast_ref::<crate::instance::AlreadyRunning>().is_some() => {
                        let remote = crate::remote::RemoteApi::new(oink_foundation::paths::data_dir());
                        if let Err(error) = remote.show_window() { tracing::error!(%error); EXIT.store(1, Ordering::Release); }
                    }
                    Err(error) => {
                        tracing::error!(%error, "backend startup failed");
                        EXIT.store(1, Ordering::Release);
                        if show {
                            on_main(move || {
                                if super::startup_macos::diagnose(&error) {
                                    retry_backend();
                                }
                                stop_loop();
                            });
                            return;
                        }
                    }
                }
                on_main(stop_loop);
            }));
        }
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> objc2_app_kit::NSApplicationTerminateReply {
            crate::update::request_quit();
            objc2_app_kit::NSApplicationTerminateReply::TerminateCancel
        }
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            tracing::info!("macOS manual reopen received");
            request_window();
            false
        }
    }
    impl Delegate {
        #[unsafe(method(statusClick:))]
        fn status_click(&self, sender: &objc2_app_kit::NSStatusBarButton) {
            let mtm = MainThreadMarker::new().expect("AppKit main thread");
            let app = NSApplication::sharedApplication(mtm);
            let Some(event) = app.currentEvent() else { return };
            if status_double_click(&event, sender) {
                close_status_popover();
                let tracked = TRACKED_MENU.with(|slot| slot.borrow().clone());
                if let Some(menu) = tracked {
                    // A reentrant button action must finish native tracking
                    // before handing activation to the separate UI process.
                    SHOW_AFTER_MENU.set(true);
                    menu.cancelTrackingWithoutAnimation();
                } else {
                    request_window();
                }
                return;
            }
            // Left click opens Oink's own rendered Status Trio-style dashboard.
            // Right click retains the native Oink control menu (device, mouse,
            // keyboard, audio and application actions). If the optional helper
            // is not installed, left click falls back to that native menu too.
            if !matches!(event.r#type(), NSEventType::RightMouseUp) {
                let existing = POPUP_PID.with(Cell::get);
                if existing > 0 {
                    // SAFETY: signal 0 only checks whether the helper is alive.
                    let alive = unsafe { libc::kill(existing, 0) == 0 };
                    if alive {
                        close_status_popover();
                        return;
                    }
                    POPUP_PID.with(|slot| slot.set(0));
                }
                if let Some(window) = sender.window() {
                    let frame = window.frame();
                    let anchor_x = frame.origin.x + frame.size.width / 2.0;
                    let anchor_top = frame.origin.y;
                    if open_status_popover(anchor_x, anchor_top) {
                        return;
                    }
                }
            } else {
                // A right click replaces the dashboard with Oink's native
                // control menu rather than leaving two panels layered.
                close_status_popover();
            }
            if let Ok(node) = super::node()
                && let Ok(view) = node.device_cards() {
                let system = objc2_foundation::NSLocale::preferredLanguages().firstObject().map_or_else(String::new, |s|s.to_string());
                let language = node.ui_preferences().map(|p|p.ui_language).unwrap_or(crate::config::UiLanguage::Auto).resolve(&system);
                let mut model = crate::native_controls::model(&view, language);
                crate::status_trio::append_menu(&mut model, language);
                let menu = crate::native_controls::macos::Menu::new(&model, |id| {
                    let id = id.to_owned();
                    std::thread::spawn(move || {
                        if id == "status-open" || id.starts_with("status-") {
                            on_main(|| {
                                if let Err(error) = super::show_status() {
                                    tracing::warn!(%error, "Status Trio panel request failed");
                                }
                            });
                            return;
                        }
                        if let Some(result) = crate::status_trio::dispatch(&id) {
                            if let Err(error) = result {
                                tracing::warn!(%error, "Status Trio native control failed");
                            }
                            return;
                        }
                        let result = super::node().and_then(|node| crate::native_controls::dispatch(&node, &id));
                        match result {
                            Ok(Some(crate::native_controls::ShellAction::Quit)) => crate::update::request_quit(),
                            Ok(Some(_)) => on_main(request_window),
                            Ok(None) => {},
                            Err(error) => tracing::warn!(%error, "native status command failed"),
                        }
                    });
                }, mtm);
                // Both button actions enter the same native menu immediately;
                // waiting for doubleClickInterval would delay every single click.
                // Track the owned menu below the status button. The context-menu
                // convenience popup keeps its own tracking session and can
                // consume the second status-button click without dismissing.
                TRACKED_MENU.with(|slot| *slot.borrow_mut() = Some(menu.menu.clone()));
                menu.menu.popUpMenuPositioningItem_atLocation_inView(
                    None, NSPoint::new(0.0, sender.bounds().origin.y), Some(sender));
                // NSMenu's nested tracking loop can consume the second mouse
                // down while dismissing the menu, without sending a button
                // action (or a local NSEvent-monitor callback). Inspect the
                // native closing event as well, after tracking has ended, so
                // opening the main window cannot leave this menu tracking.
                TRACKED_MENU.with(|slot| slot.borrow_mut().take());
                let closing_double = app.currentEvent().is_some_and(|closing|
                    closing.timestamp() > event.timestamp() && status_double_click(&closing, sender));
                if SHOW_AFTER_MENU.replace(false) || closing_double {
                    request_window();
                }
            }
        }


    }
);

impl Delegate {
    fn new(
        launch: Launch,
        smoke: bool,
        startup: Option<(oink_network::NetworkConfig, crate::instance::InstanceLock)>,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(LaunchState {
            launch,
            smoke,
            startup: RefCell::new(startup),
        });
        // SAFETY: NSObject initializer on the just-allocated subclass.
        unsafe { msg_send![super(this), init] }
    }
    fn menu(&self) {
        let mtm = MainThreadMarker::new().expect("AppKit main thread");
        // Status Trio's main menu bar item is 42 pt wide on this system;
        // NSStatusBar adds two points of padding around the requested length.
        let status_item = NSStatusBar::systemStatusBar().statusItemWithLength(40.0);
        if let Some(button) = status_item.button(mtm) {
            let initial = status_trio_status_icon(
                &crate::status_icon::StatusIconState::default(),
                // The original artwork uses white glyphs against the menu
                // bar's dark wallpaper; system_dark reports the app's Aqua
                // theme rather than the contrast of that backdrop.
                true,
            );
            button.setImage(Some(&initial));
            button.setImagePosition(NSCellImagePosition::ImageLeft);
            button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
            // Keep actions on the button instead of assigning status_item.menu:
            // AppKit bypasses actions for an attached menu, including our
            // double-click path to the main window.
            // SAFETY: delegate outlives the status item; selector matches sender.
            unsafe {
                button.setTarget(Some(self));
                button.setAction(Some(sel!(statusClick:)));
            }
        }
        MENU.with(|slot| {
            *slot.borrow_mut() = Some(Menu {
                status_item,
                presentation: crate::tray::TrayPresentation::default(),
            })
        });
        // Match Status Trio's composite live icon: battery ring, centre
        // network glyph and four volume dots, refreshed in the background.
        std::thread::spawn(|| {
            let mut rendered: Option<crate::status_icon::StatusIconState> = None;
            loop {
                let state = crate::status_trio::menu_bar_icon_state();
                let wait = if state.battery_percent.is_none() && state.volume_percent.is_none() {
                    Duration::from_millis(800)
                } else {
                    if rendered.as_ref() != Some(&state) {
                        rendered = Some(state.clone());
                        on_main(move || {
                            let mtm = MainThreadMarker::new().expect("AppKit main thread");
                            let image = status_trio_status_icon(&state, true);
                            MENU.with(|slot| {
                                if let Some(menu) = slot.borrow().as_ref()
                                    && let Some(button) = menu.status_item.button(mtm)
                                {
                                    button.setTitle(&NSString::from_str(""));
                                    button.setImage(Some(&image));
                                    button.setImagePosition(NSCellImagePosition::ImageLeft);
                                }
                            });
                        });
                    }
                    Duration::from_secs(2)
                };
                std::thread::sleep(wait);
            }
        });
    }
}

pub(super) fn run(launch: Launch, smoke: bool) -> u8 {
    let entered = Instant::now();
    if !smoke {
        crate::logs::init_service();
        tracing::info!(
            pid = std::process::id(),
            pre_log_ms = entered.elapsed().as_millis() as u64,
            "macOS backend process starting"
        );
    }
    if launch == Launch::Reopen {
        let dir = oink_foundation::paths::data_dir();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (Some(backend), Some(ui)) = (crate::instance::is_running(&dir), crate::instance::is_ui_running(&dir))
            else {
                eprintln!("process ownership unavailable");
                return 1;
            };
            if !backend && !ui {
                break;
            }
            if Instant::now() >= deadline {
                return 1;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let net = if smoke {
        match super::smoke::network() {
            Ok(net) => net,
            Err(error) => {
                eprintln!("{error}");
                return 1;
            }
        }
    } else {
        oink_network::NetworkConfig::default()
    };
    // Parallel helper launches can both observe an empty home. Only the
    // winner starts a host; the initiating UI handles the owner's hello.
    let claim = if launch == Launch::Login {
        match crate::instance::acquire(&net.data_dir) {
            Ok(lock) => Ok(Some(lock)),
            Err(error) if error.is::<crate::instance::AlreadyRunning>() && !smoke => Ok(None),
            Err(error) => Err(error),
        }
    } else {
        super::claim_instance(&net.data_dir)
    };
    let lock = {
        match claim {
            Ok(Some(lock)) => lock,
            Ok(None) => return 0,
            Err(error) if launch != Launch::Login && !smoke && super::startup_macos::diagnose(&error) => {
                retry_backend();
                return 1;
            }
            Err(error) => {
                tracing::error!(%error, "could not acquire backend ownership");
                return 1;
            }
        }
    };
    if smoke {
        crate::logs::init_service();
    }
    run_application(launch, smoke, (net, lock))
}

fn retry_backend() {
    // Start a fresh process image after host teardown. AppKit's application
    // delegate only receives applicationDidFinishLaunching once per process.
    let error = super::startup_macos::restart_process();
    tracing::error!(%error, "could not restart backend");
}

fn run_application(
    launch: Launch,
    smoke: bool,
    startup: (oink_network::NetworkConfig, crate::instance::InstanceLock),
) -> u8 {
    let mtm = MainThreadMarker::new().expect("backend entry must run on the main thread");
    let started = Instant::now();
    tracing::info!("initializing AppKit application");
    let app = NSApplication::sharedApplication(mtm);
    tracing::info!(
        ms = started.elapsed().as_millis() as u64,
        "AppKit application initialized"
    );
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let delegate = Delegate::new(launch, smoke, Some(startup), mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
    app.setDelegate(None);
    MENU.with(|slot| *slot.borrow_mut() = None);
    EXIT.load(Ordering::Acquire)
}

pub(super) fn stop_loop() {
    let mtm = MainThreadMarker::new().expect("AppKit main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.stop(None);
    // AppKit stop is observed on its next event. A local application event wakes
    // the event loop; this does not inject keyboard or mouse input into the system.
    if let Some(event) =
        NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,
            NSPoint::new(0.0, 0.0),
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            0,
            0,
            0,
        )
    {
        app.postEvent_atStart(&event, true);
    }
}

#[repr(C)]
struct DispatchQueue {
    _private: [u8; 0],
}
unsafe extern "C" {
    static _dispatch_main_q: DispatchQueue;
    fn dispatch_async_f(queue: *const DispatchQueue, context: *mut c_void, work: extern "C" fn(*mut c_void));
}
type Job = Box<dyn FnOnce() + Send>;
extern "C" fn execute(context: *mut c_void) {
    // SAFETY: on_main transfers one Box<Job> to this callback, invoked exactly once.
    let job = unsafe { Box::from_raw(context.cast::<Job>()) };
    job();
}
pub(super) fn on_main(f: impl FnOnce() + Send + 'static) {
    let job: Box<Job> = Box::new(Box::new(f));
    // SAFETY: a Box<Job> is transferred exactly once to execute on the main queue.
    // AppKit objects and their destructors must stay on that queue.
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, Box::into_raw(job).cast(), execute) };
}

pub(super) fn set_status_icon_visible(visible: bool) {
    on_main(move || {
        MENU.with(|slot| {
            if let Some(menu) = slot.borrow().as_ref() {
                menu.status_item.setVisible(visible);
            }
        })
    });
}

#[cfg(all(test, debug_assertions))]
mod tests {
    #[test]
    fn embedded_status_icon_loads_as_accessible_template() {
        // NSImage can be created independently of NSApplication: this test never
        // creates a status item, starts a host, or contacts the installed app.
        objc2::rc::autoreleasepool(|_| {
            use crate::tray::{TrayLook, TrayState};
            for state in [
                TrayState::Default,
                TrayState::Cursor,
                TrayState::Locked,
                TrayState::Game,
                TrayState::ScreenOff,
                TrayState::Paused,
            ] {
                for solid in [false, true] {
                    let image = super::status_icon(TrayLook { state, solid });
                    assert!(image.isValid());
                    assert!(image.isTemplate());
                    assert!(!image.representations().is_empty());
                    assert!(
                        image
                            .representations()
                            .iter()
                            .all(|rep| rep.pixelsWide() > 0 && rep.pixelsHigh() > 0)
                    );
                    assert_eq!(image.size(), objc2_foundation::NSSize::new(16.0, 16.0));
                    assert_eq!(image.accessibilityDescription().unwrap().to_string(), "Oink");
                }
            }
        });
    }
}
