//! Pure-Rust D-Bus StatusNotifierItem tray backend for desktop Linux (`ksni`).
//!
//! Uses `ksni` over D-Bus without linking `libgtk-3` or `libayatana-appindicator3`.

use std::time::Duration;

use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::icon::{Ink, render_rgba, rgba_to_argb_network_order};
use crate::{DesktopSettings, TraySnapshot, copy_to_clipboard, open_in_browser};

struct OortKsniTray {
    snapshot: TraySnapshot,
    shutdown: CancellationToken,
}

impl ksni::Tray for OortKsniTray {
    fn id(&self) -> String {
        "oort-server".into()
    }

    fn title(&self) -> String {
        "Oort".into()
    }

    /// Light ink: GNOME, Waybar and most StatusNotifier panels are dark. Several sizes let
    /// the host pick a sharp one for its panel height and scale.
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [22, 32, 48]
            .into_iter()
            .map(|size| ksni::Icon {
                width: size as i32,
                height: size as i32,
                data: rgba_to_argb_network_order(&render_rgba(
                    self.snapshot.state,
                    Ink::Light,
                    size,
                )),
            })
            .collect()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Oort".into(),
            description: self.snapshot.tooltip.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
        if let Err(e) = open_in_browser(&self.snapshot.server_url) {
            tracing::warn!(error = %e, "failed to open Oort in browser from tray");
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = Vec::new();

        items.push(
            StandardItem {
                label: self.snapshot.tooltip.clone(),
                enabled: false,
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);

        items.push(
            StandardItem {
                label: "Open Oort".into(),
                activate: Box::new(|this: &mut Self, _xdg_token| {
                    if let Err(e) = open_in_browser(&this.snapshot.server_url) {
                        tracing::warn!(error = %e, "failed to open Oort in browser");
                    }
                }),
                ..Default::default()
            }
            .into(),
        );

        if !self.snapshot.waiting_approval.is_empty() {
            items.push(MenuItem::Separator);
            items.push(
                StandardItem {
                    label: format!(
                        "Waiting for Approval ({})",
                        self.snapshot.waiting_approval.len()
                    ),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
            for sess in &self.snapshot.waiting_approval {
                let url = sess.url.clone();
                let label = match &sess.tool_name {
                    Some(tool) => format!("{} ({})", sess.title, tool),
                    None => sess.title.clone(),
                };
                items.push(
                    StandardItem {
                        label,
                        activate: Box::new(move |_this: &mut Self, _xdg_token| {
                            if let Err(e) = open_in_browser(&url) {
                                tracing::warn!(error = %e, "failed to open approval session");
                            }
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        if !self.snapshot.running_sessions.is_empty() {
            items.push(MenuItem::Separator);
            items.push(
                StandardItem {
                    label: format!(
                        "Running Sessions ({})",
                        self.snapshot.running_sessions.len()
                    ),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
            for sess in &self.snapshot.running_sessions {
                let url = sess.url.clone();
                items.push(
                    StandardItem {
                        label: sess.title.clone(),
                        activate: Box::new(move |_this: &mut Self, _xdg_token| {
                            if let Err(e) = open_in_browser(&url) {
                                tracing::warn!(error = %e, "failed to open running session");
                            }
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Copy Server URL".into(),
                activate: Box::new(|this: &mut Self, _xdg_token| {
                    if let Err(e) = copy_to_clipboard(&this.snapshot.server_url) {
                        tracing::warn!(error = %e, "failed to copy server URL");
                    }
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Quit Oort".into(),
                activate: Box::new(|this: &mut Self, _xdg_token| {
                    tracing::info!("quit requested from system tray");
                    this.shutdown.cancel();
                }),
                ..Default::default()
            }
            .into(),
        );

        items
    }
}

pub(crate) fn run(
    initial: TraySnapshot,
    mut rx: watch::Receiver<TraySnapshot>,
    shutdown: CancellationToken,
    settings: DesktopSettings,
) -> Result<(), String> {
    if settings.open_browser_on_launch {
        let _ = open_in_browser(&initial.server_url);
    }

    let tray = OortKsniTray {
        snapshot: initial,
        shutdown: shutdown.clone(),
    };
    let handle = tray
        .spawn()
        .map_err(|e| format!("ksni StatusNotifierItem init failed: {e}"))?;

    tracing::info!("system tray active (backend = ksni)");

    while !shutdown.is_cancelled() {
        if rx.has_changed().unwrap_or(false) {
            let next = rx.borrow_and_update().clone();
            handle.update(move |t| {
                t.snapshot = next;
            });
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    handle.shutdown();
    Ok(())
}
