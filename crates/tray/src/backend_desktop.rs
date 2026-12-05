//! Native system tray backend for macOS and Windows (`tray-icon` + `muda`).
//!
//! Runs on the OS main thread as required by AppKit (macOS) and Win32 message pumps (Windows).

use std::collections::HashMap;
#[cfg(target_os = "windows")]
use std::time::Duration;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use crate::icon::{ICON_SIZE, render_rgba};
use crate::{DesktopSettings, TraySnapshot, copy_to_clipboard, open_in_browser};

const ID_OPEN: &str = "oort.open";
const ID_COPY: &str = "oort.copy";
const ID_QUIT: &str = "oort.quit";
const SESSION_PREFIX: &str = "oort.session.";

fn build_icon(state: crate::TrayIconState) -> Result<Icon, String> {
    let rgba = render_rgba(state);
    Icon::from_rgba(rgba, ICON_SIZE, ICON_SIZE).map_err(|e| format!("build tray icon: {e}"))
}

fn build_menu(snapshot: &TraySnapshot) -> Result<(Menu, HashMap<String, String>), String> {
    let menu = Menu::new();
    let mut session_urls = HashMap::new();

    let status_item = MenuItem::new(&snapshot.tooltip, false, None);
    menu.append(&status_item)
        .map_err(|e| format!("menu append: {e}"))?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(|e| format!("menu append: {e}"))?;

    let open_item = MenuItem::with_id(MenuId::new(ID_OPEN), "Open Oort", true, None);
    menu.append(&open_item)
        .map_err(|e| format!("menu append: {e}"))?;

    if !snapshot.waiting_approval.is_empty() {
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("menu append: {e}"))?;
        let header = MenuItem::new(
            format!("Waiting for Approval ({})", snapshot.waiting_approval.len()),
            false,
            None,
        );
        menu.append(&header)
            .map_err(|e| format!("menu append: {e}"))?;
        for sess in &snapshot.waiting_approval {
            let id = format!("{SESSION_PREFIX}approval.{}", sess.id);
            let label = match &sess.tool_name {
                Some(tool) => format!("{} ({})", sess.title, tool),
                None => sess.title.clone(),
            };
            let item = MenuItem::with_id(MenuId::new(id.clone()), label, true, None);
            menu.append(&item)
                .map_err(|e| format!("menu append: {e}"))?;
            session_urls.insert(id, sess.url.clone());
        }
    }

    if !snapshot.running_sessions.is_empty() {
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("menu append: {e}"))?;
        let header = MenuItem::new(
            format!("Running Sessions ({})", snapshot.running_sessions.len()),
            false,
            None,
        );
        menu.append(&header)
            .map_err(|e| format!("menu append: {e}"))?;
        for sess in &snapshot.running_sessions {
            let id = format!("{SESSION_PREFIX}running.{}", sess.id);
            let item = MenuItem::with_id(MenuId::new(id.clone()), &sess.title, true, None);
            menu.append(&item)
                .map_err(|e| format!("menu append: {e}"))?;
            session_urls.insert(id, sess.url.clone());
        }
    }

    menu.append(&PredefinedMenuItem::separator())
        .map_err(|e| format!("menu append: {e}"))?;
    let copy_item = MenuItem::with_id(MenuId::new(ID_COPY), "Copy Server URL", true, None);
    menu.append(&copy_item)
        .map_err(|e| format!("menu append: {e}"))?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(|e| format!("menu append: {e}"))?;
    let quit_item = MenuItem::with_id(MenuId::new(ID_QUIT), "Quit Oort", true, None);
    menu.append(&quit_item)
        .map_err(|e| format!("menu append: {e}"))?;

    Ok((menu, session_urls))
}

pub(crate) fn run(
    initial: TraySnapshot,
    mut rx: watch::Receiver<TraySnapshot>,
    shutdown: CancellationToken,
    settings: DesktopSettings,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    init_macos_app(settings.background_mode);

    if settings.open_browser_on_launch {
        let _ = open_in_browser(&initial.server_url);
    }

    let (menu, mut session_urls) = build_menu(&initial)?;
    let icon = build_icon(initial.state)?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(&initial.tooltip)
        .with_icon(icon)
        .build()
        .map_err(|e| format!("create tray icon: {e}"))?;

    tracing::info!("system tray active (backend = tray-icon+muda)");

    let mut current = initial;
    let menu_rx = MenuEvent::receiver();
    let tray_rx = TrayIconEvent::receiver();

    while !shutdown.is_cancelled() {
        pump_os_events();

        while let Ok(ev) = menu_rx.try_recv() {
            let id = ev.id.as_ref();
            if id == ID_OPEN {
                let _ = open_in_browser(&current.server_url);
            } else if id == ID_COPY {
                let _ = copy_to_clipboard(&current.server_url);
            } else if id == ID_QUIT {
                tracing::info!("quit requested from system tray");
                shutdown.cancel();
            } else if let Some(url) = session_urls.get(id) {
                let _ = open_in_browser(url);
            }
        }

        while let Ok(ev) = tray_rx.try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                #[cfg(target_os = "windows")]
                {
                    let _ = open_in_browser(&current.server_url);
                }
            }
        }

        if rx.has_changed().unwrap_or(false) {
            let next = rx.borrow_and_update().clone();
            if next != current {
                if let Ok((next_menu, next_urls)) = build_menu(&next) {
                    tray.set_menu(Some(Box::new(next_menu)));
                    session_urls = next_urls;
                }
                if next.state != current.state
                    && let Ok(next_icon) = build_icon(next.state)
                {
                    let _ = tray.set_icon(Some(next_icon));
                }
                let _ = tray.set_tooltip(Some(&next.tooltip));
                current = next;
            }
        }

        // macOS waits for events inside `pump_os_events`; Windows only peeks.
        #[cfg(target_os = "windows")]
        std::thread::sleep(Duration::from_millis(50));
    }

    drop(tray);
    Ok(())
}

#[cfg(target_os = "macos")]
fn init_macos_app(background_mode: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        let policy = if background_mode {
            NSApplicationActivationPolicy::Accessory
        } else {
            NSApplicationActivationPolicy::Regular
        };
        app.setActivationPolicy(policy);
        // What `[NSApp run]` would do first: without it the app never becomes a fully
        // launched AppKit client and the status item does not get its clicks.
        app.finishLaunching();
    }
}

/// Dispatches pending AppKit events, waiting up to 50 ms for the first one.
///
/// Clicks on the menu bar icon arrive as `NSEvent`s in the application's queue, so they
/// must be dequeued and handed to `sendEvent:` (as `[NSApp run]` does); only spinning the
/// `NSRunLoop` leaves them undelivered and the icon does nothing when clicked.
#[cfg(target_os = "macos")]
fn pump_os_events() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEventMask};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let mut until = NSDate::dateWithTimeIntervalSinceNow(0.05);
    // SAFETY: an immutable `NSString` constant exported by Foundation.
    let mode = unsafe { NSDefaultRunLoopMode };
    while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
        NSEventMask::Any,
        Some(&until),
        mode,
        true,
    ) {
        app.sendEvent(&event);
        // Drain whatever else is queued without waiting again.
        until = NSDate::distantPast();
    }
    app.updateWindows();
}

#[cfg(target_os = "windows")]
fn pump_os_events() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
