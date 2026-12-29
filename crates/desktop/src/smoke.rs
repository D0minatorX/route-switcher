//! Exercise the real demo window and render its native GTK scene on the active display.
use crate::ui::Ui;
use adw::prelude::*;
use gtk::{gdk, glib, graphene};
use serde_json::json;
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

pub fn start(ui: &Rc<Ui>, app: &adw::Application, dir: Option<PathBuf>, failed: Rc<Cell<bool>>) {
    let ui = Rc::clone(ui);
    let app = app.clone();
    failed.set(true);
    glib::spawn_future_local(async move {
        match exercise(&ui, dir.as_deref()).await {
            Ok(()) => {
                failed.set(false);
                println!("Native desktop smoke passed.");
            }
            Err(e) => eprintln!("Native desktop smoke failed: {e}"),
        }
        app.quit();
    });
}
async fn pause(ms: u64) {
    glib::timeout_future(Duration::from_millis(ms)).await;
}
async fn until(reason: &str, mut predicate: impl FnMut() -> bool) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !predicate() {
        if Instant::now() > deadline {
            return Err(format!("Timed out waiting for {reason}"));
        }
        pause(35).await;
    }
    Ok(())
}
fn check(v: bool, msg: &str) -> Result<(), String> {
    if v { Ok(()) } else { Err(msg.into()) }
}
fn render(w: &impl IsA<gtk::Widget>) -> Result<gdk::Texture, String> {
    let w = w.upcast_ref::<gtk::Widget>();
    let (width, height) = (w.width(), w.height());
    check(
        w.is_mapped() && width > 0 && height > 0,
        "Widget is unmapped or empty",
    )?;
    let paintable = gtk::WidgetPaintable::new(Some(w));
    let content = gtk::Snapshot::new();
    paintable.snapshot(&content, width.into(), height.into());
    let child = content.to_node().ok_or("GTK produced an empty scene")?;
    let bounds = graphene::Rect::new(0., 0., width as f32, height as f32);
    let snap = gtk::Snapshot::new();
    snap.append_color(
        if adw::StyleManager::default().is_dark() {
            &gdk::RGBA::BLACK
        } else {
            &gdk::RGBA::WHITE
        },
        &bounds,
    );
    snap.append_node(child);
    let renderer = w
        .native()
        .and_then(|n| n.renderer())
        .ok_or("Native renderer unavailable")?;
    Ok(renderer.render_texture(
        snap.to_node().ok_or("Empty composited scene")?,
        Some(&bounds),
    ))
}
async fn capture(
    w: &impl IsA<gtk::Widget>,
    dir: Option<&Path>,
    name: &str,
) -> Result<gdk::Texture, String> {
    // GTK invalidates cached render nodes between a layout change and its next paint.
    let deadline = Instant::now() + Duration::from_secs(3);
    let texture = loop {
        match render(w) {
            Ok(texture) => break texture,
            Err(_) if Instant::now() < deadline => pause(19).await,
            Err(e) => return Err(format!("{name}: {e}")),
        }
    };
    if let Some(dir) = dir {
        let path = dir.join(format!("{name}.png"));
        texture
            .save_to_png(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(texture)
}
async fn visible(ui: &Ui, title: &str) -> Result<adw::Dialog, String> {
    until(title, || {
        !ui.busy.get()
            && ui
                .win
                .visible_dialog()
                .is_some_and(|d| d.title() == title && d.is_mapped())
    })
    .await?;
    pause(300).await;
    ui.win
        .visible_dialog()
        .ok_or_else(|| format!("{title} disappeared"))
}
fn descendant<T: IsA<gtk::Widget> + glib::types::StaticType>(
    root: &impl IsA<gtk::Widget>,
    test: &impl Fn(&T) -> bool,
) -> Option<T> {
    let w = root.upcast_ref::<gtk::Widget>();
    if let Some(child) = w.clone().downcast::<T>().ok().filter(test) {
        return Some(child);
    }
    let mut child = w.first_child();
    while let Some(w) = child {
        if let Some(found) = descendant(&w, test) {
            return Some(found);
        }
        child = w.next_sibling();
    }
    None
}
fn find_button(root: &impl IsA<gtk::Widget>, name: &str) -> Result<gtk::Button, String> {
    descendant(root, &|b: &gtk::Button| {
        b.label().as_deref() == Some(name) || b.tooltip_text().as_deref() == Some(name)
    })
    .ok_or_else(|| format!("Missing button: {name}"))
}
async fn dismiss(ui: &Ui, d: &adw::Dialog) -> Result<(), String> {
    d.force_close();
    until("dialog dismissal", || ui.win.visible_dialog().is_none()).await
}
async fn exercise(ui: &Rc<Ui>, dir: Option<&Path>) -> Result<(), String> {
    check(ui.demo, "Read-only preview required")?;
    if let Some(dir) = dir {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Cannot create snapshot directory: {e}"))?;
    }
    until("initial demo snapshot", || {
        !ui.busy.get() && !ui.data.borrow().is_null() && ui.win.is_mapped()
    })
    .await?;
    let style = adw::StyleManager::default();
    style.set_color_scheme(adw::ColorScheme::ForceDark);
    let settings = ui.win.settings();
    let old_animations = settings.is_gtk_enable_animations();
    settings.set_gtk_enable_animations(true);
    pause(350).await;
    let vpn = route_switcher_core::demo_snapshot();
    check(
        ui.flow.paths().len() == 4 && ui.flow.animating(),
        "Verified VPN path or animation missing",
    )?;
    capture(&ui.win, dir, "dark-vpn").await?;
    find_button(&ui.win, "Firewall")?.emit_clicked();
    let firewall = visible(ui, "Firewall · UFW").await?;
    find_button(&firewall, "Allow incoming")?;
    find_button(&firewall, "Block incoming")?;
    find_button(&firewall, "Load / refresh current rules…")?;
    capture(&firewall, dir, "firewall").await?;
    dismiss(ui, &firewall).await?;
    let restore = find_button(&ui.win, "Restore saved connection priorities")?;
    check(
        restore.ancestor(adw::HeaderBar::static_type()).is_some(),
        "Restore is not in the header",
    )?;
    let tray = descendant(&ui.win, &|b: &gtk::MenuButton| {
        b.label().as_deref() == Some("Tray settings")
    })
    .ok_or("Missing visible Tray settings button")?;
    tray.popup();
    pause(150).await;
    let popover = tray.popover().ok_or("Missing tray settings popover")?;
    find_button(&popover, "Install top bar indicator…")?;
    check(
        ui.direction.model().is_some_and(|m| m.n_items() == 2),
        "Missing download/upload choices",
    )?;
    // GtkPopover is a native surface; snapshot its content widget.
    let content = popover.child().ok_or("Missing tray popover content")?;
    capture(&content, dir, "tray-settings").await?;
    tray.popdown();
    pause(100).await;
    capture(&ui.flow.widget, dir, "flow-vpn").await?;
    let mut direct = vpn.clone();
    direct["mode"] = "system".into();
    direct["effective"] = json!({"device":"enp3s0","physical_device":"enp3s0","vpn":false,"text":"Internet source: Ethernet (enp3s0) → Internet"});
    direct["devices"][1]["connectivity"] = "full".into();
    direct["devices"][0]["connectivity"] = "none".into();
    direct["tunnels"] = json!([{"connection":"Private LAN","device":"tailscale0"}]);
    direct["devices"][2] =
        json!({"type":"tun","device":"tailscale0","state":"connected","connection":"Private LAN"});
    direct["details"]="DEVICE    TYPE       STATE       CONNECTION\nwlan0     wifi       connected   Home Wi-Fi\nenp3s0    ethernet   connected   Wired network\ntailscale0 tun       connected   Private LAN".into();
    ui.show(direct.clone());
    pause(350).await;
    check(
        descendant(&ui.win, &|w: &gtk::Label| {
            w.text() == "System default" && w.is_visible()
        })
        .is_some(),
        "Missing system preference chip",
    )?;
    check(
        descendant(&ui.win, &|b: &gtk::Button| {
            b.has_css_class("connection") && b.has_css_class("selected")
        })
        .is_none(),
        "Automatic mode highlighted a preferred adapter",
    )?;
    let paths = ui.flow.paths();
    check(
        paths.len() == 3 && !paths[0].active && paths[1].active && paths[2].active,
        "Private tunnel obscured direct Ethernet route",
    )?;
    capture(&ui.win, dir, "dark-direct").await?;
    let first = capture(&ui.flow.widget, dir, "flow-direct-a")
        .await?
        .save_to_png_bytes();
    let mut previous_phase = ui.flow.phase.get();
    until("a second compositor animation frame", || {
        ui.flow.phase.get() != previous_phase
    })
    .await?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        pause(35).await;
        let second = capture(&ui.flow.widget, dir, "flow-direct-b")
            .await?
            .save_to_png_bytes();
        if second != first {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!(
                "Animation clock advanced but rendered particles stayed fixed ({} → {})",
                previous_phase,
                ui.flow.phase.get()
            ));
        }
    }
    if let Some(dir) = dir {
        let frames = dir.join("frames");
        std::fs::create_dir_all(&frames).map_err(|e| e.to_string())?;
        for i in 0..20 {
            previous_phase = ui.flow.phase.get();
            until("compositor animation frame", || {
                ui.flow.phase.get() != previous_phase
            })
            .await?;
            capture(&ui.flow.widget, Some(&frames), &format!("direct-{i:02}")).await?;
            pause(48).await;
        }
    }
    settings.set_gtk_enable_animations(false);
    let phase = ui.flow.phase.get();
    pause(120).await;
    check(
        !ui.flow.animating() && phase == ui.flow.phase.get(),
        "Animation continued with reduced motion",
    )?;
    capture(&ui.win, dir, "reduced-motion").await?;
    settings.set_gtk_enable_animations(true);
    let mut offline = direct.clone();
    offline["internet"] = "none".into();
    offline["effective"] = json!({"vpn":false,"device":null,"physical_device":null,"text":"No IPv4 internet route found"});
    for r in offline["devices"].as_array_mut().unwrap() {
        r["state"] = "disconnected".into();
        r["connectivity"] = "none".into();
        r["addresses"] = json!([]);
        if r["type"] == "ethernet" {
            r["carrier"] = false.into();
        }
    }
    offline["tunnels"] = json!([]);
    offline["details"] = "No active adapters".into();
    ui.show(offline);
    pause(100).await;
    check(
        !ui.flow.animating() && ui.flow.paths().iter().all(|p| !p.active),
        "Offline flow animated",
    )?;
    capture(&ui.win, dir, "offline").await?;
    ui.show(direct.clone());
    style.set_color_scheme(adw::ColorScheme::ForceLight);
    pause(350).await;
    capture(&ui.win, dir, "light-direct").await?;
    ui.win.set_default_size(520, 800);
    until("narrow layout", || {
        ui.flow.layout.orientation() == gtk::Orientation::Vertical && ui.win.width() < 760
    })
    .await?;
    pause(250).await;
    capture(&ui.win, dir, "narrow-direct").await?;
    capture(&ui.flow.widget, dir, "flow-narrow").await?;
    ui.flow.widget.set_visible(false);
    check(
        !ui.flow.animating(),
        "Unmapped diagram kept its frame callback",
    )?;
    ui.flow.widget.set_visible(true);
    ui.win.set_default_size(940, 940);
    until("wide layout", || {
        ui.flow.layout.orientation() == gtk::Orientation::Horizontal
    })
    .await?;
    style.set_color_scheme(adw::ColorScheme::ForceDark);
    pause(280).await;
    ui.profiles();
    let d = visible(ui, "Connection profiles").await?;
    capture(&ui.win, dir, "profiles").await?;
    find_button(&d, "Delete profile")?.emit_clicked();
    pause(220).await;
    let confirm = ui
        .win
        .visible_dialog()
        .ok_or("Delete confirmation missing")?;
    check(
        confirm.is::<adw::AlertDialog>() && confirm != d,
        "Delete bypassed confirmation",
    )?;
    capture(&ui.win, dir, "delete-confirmation").await?;
    confirm.force_close();
    pause(240).await;
    find_button(&d, "Edit profile")?.emit_clicked();
    let editor = visible(ui, "Edit profile").await?;
    find_button(&editor, "Replace saved assignments with current setup")?.emit_clicked();
    until("capture assignments", || !ui.busy.get()).await?;
    capture(&ui.win, dir, "profile-editor").await?;
    dismiss(ui, &editor).await?;
    ui.apps();
    let d = visible(ui, "Per-app routing").await?;
    capture(&ui.win, dir, "per-app-dark").await?;
    dismiss(ui, &d).await?;
    ui.setup();
    let d = visible(ui, "Settings").await?;
    check(
        find_button(&d, "Check for updates").is_ok(),
        "Settings update button missing",
    )?;
    check(
        descendant(&d, &|l: &gtk::Label| {
            l.text() == format!("Route Switcher {}", env!("CARGO_PKG_VERSION"))
        })
        .is_some(),
        "Settings version missing",
    )?;
    find_button(&d, "Check for updates")?.emit_clicked();
    check(!ui.busy.get(), "Preview contacted GitHub")?;
    capture(&ui.win, dir, "setup").await?;
    dismiss(ui, &d).await?;
    ui.combine();
    pause(230).await;
    let d = ui.win.visible_dialog().ok_or("Combine dialog missing")?;
    capture(&ui.win, dir, "combine").await?;
    dismiss(ui, &d).await?;
    ui.about();
    pause(230).await;
    let d = ui.win.visible_dialog().ok_or("About dialog missing")?;
    check(d.is::<adw::AboutDialog>(), "About dialog has wrong type")?;
    dismiss(ui, &d).await?;
    ui.info.set_reveal_child(true);
    pause(300).await;
    if let Some(scroller) = ui
        .info
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
    {
        let adj = scroller.vadjustment();
        adj.set_value(adj.upper() - adj.page_size());
    }
    pause(100).await;
    capture(&ui.win, dir, "info").await?;
    // Exercise rejected actions after capturing the clean dialog examples.
    ui.setup();
    let d = visible(ui, "Settings").await?;
    find_button(&d, "Install helper")?.emit_clicked();
    check(!ui.busy.get(), "Preview attempted helper installation")?;
    dismiss(ui, &d).await?;
    ui.apps();
    let d = visible(ui, "Per-app routing").await?;
    let search =
        descendant(&d, &|_: &gtk::SearchEntry| true).ok_or("Missing application search")?;
    search.set_text("Chat");
    pause(260).await;
    let matches = descendant(&d, &|r: &adw::ActionRow| {
        r.title() == "Chat" && r.is_child_visible()
    })
    .ok_or("App search hid its match")?;
    check(
        descendant(&d, &|r: &adw::ActionRow| {
            r.title() == "Browser" && r.is_child_visible()
        })
        .is_none(),
        "App search left non-matches visible",
    )?;
    let dropdown =
        descendant(&matches, &|_: &gtk::DropDown| true).ok_or("Missing per-app dropdown")?;
    for index in [0, 1, 2] {
        dropdown.set_selected(index);
        find_button(&matches, "Launch app with this connection")?.emit_clicked();
        check(!ui.busy.get(), "Preview attempted a real app launch")?;
    }
    dismiss(ui, &d).await?;
    ui.profiles();
    let d = visible(ui, "Connection profiles").await?;
    find_button(&d, "Edit profile")?.emit_clicked();
    let editor = visible(ui, "Edit profile").await?;
    let entry = descendant(&editor, &|_: &gtk::Entry| true).ok_or("Profile name entry missing")?;
    entry.set_text("");
    find_button(&editor, "Save changes")?.emit_clicked();
    pause(210).await;
    let error = ui
        .win
        .visible_dialog()
        .ok_or("Editor validation error missing")?;
    check(
        error.is::<adw::AlertDialog>(),
        "Invalid name was silently accepted",
    )?;
    error.force_close();
    pause(230).await;
    check(
        ui.win.visible_dialog().as_ref() == Some(&editor),
        "Validation closed the profile editor",
    )?;
    dismiss(ui, &editor).await?;
    check(
        !ui.service.paths.config.exists() && !ui.service.paths.state.exists(),
        "Read-only demo wrote to its private home",
    )?;
    settings.set_gtk_enable_animations(old_animations);
    Ok(())
}

#[cfg(test)]
mod profile_ui_test {
    use super::*;
    use crate::Options;
    use gtk::gio;
    use route_switcher_core::Service;

    #[gtk::test]
    #[ignore = "requires a private GTK display"]
    fn automatic_refresh_does_not_dim_controls_or_show_idle_status() {
        adw::init().unwrap();
        let home = tempfile::tempdir().unwrap();
        let app = adw::Application::builder()
            .application_id("local.routeswitcher.QuietRefreshTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::build(
            &app,
            Service::with_home(home.path().to_owned()),
            &Options {
                demo: true,
                ..Options::default()
            },
        );
        Ui::finish_refresh(
            &ui,
            Ok((
                route_switcher_core::demo_snapshot(),
                crate::ui::demo_helper(),
                Some("Preview".into()),
            )),
        );
        let restore = find_button(&ui.win, "Restore saved connection priorities").unwrap();
        ui.refresh_background();
        assert!(
            restore.is_sensitive(),
            "Automatic refresh dimmed the controls"
        );
        assert!(
            !ui.busy.get(),
            "Automatic observation blocked foreground actions"
        );
        glib::MainContext::default()
            .block_on(async {
                until("background refresh completion", || !ui.observing.get()).await?;
                check(
                    descendant(&ui.win, &|l: &gtk::Label| l.text() == "Ready.").is_none(),
                    "Idle Ready status remains",
                )
            })
            .unwrap();
        ui.win.close();
    }

    #[gtk::test]
    #[ignore = "requires a private GTK display"]
    fn idle_status_is_hidden_and_old_observations_cannot_overwrite_actions() {
        adw::init().unwrap();
        let home = tempfile::tempdir().unwrap();
        let app = adw::Application::builder()
            .application_id("local.routeswitcher.RefreshOrderTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::build(
            &app,
            Service::with_home(home.path().to_owned()),
            &Options::default(),
        );
        Ui::finish_refresh(
            &ui,
            Ok((
                route_switcher_core::demo_snapshot(),
                crate::ui::demo_helper(),
                Some("Current".into()),
            )),
        );
        assert!(descendant(&ui.win, &|l: &gtk::Label| l.text() == "Ready.").is_none());
        let called = Rc::new(Cell::new(false));
        let stale_called = called.clone();
        let (send, receive) = std::sync::mpsc::channel();
        ui.observe(
            move |_, _| {
                receive
                    .recv_timeout(Duration::from_secs(3))
                    .map_err(|e| e.to_string())
            },
            move |_, _| stale_called.set(true),
        );
        let foreground_done = Rc::new(Cell::new(false));
        let done = foreground_done.clone();
        ui.worker(|_, _| Ok(()), move |_, _| done.set(true));
        glib::MainContext::default()
            .block_on(async {
                until("foreground action completion", || foreground_done.get()).await?;
                send.send(()).map_err(|e| e.to_string())?;
                until("old observation discarded", || !ui.observing.get()).await?;
                check(
                    !called.get(),
                    "An old background observation overwrote a newer foreground action",
                )
            })
            .unwrap();
        ui.win.close();
    }

    // Run explicitly with a display. Only profile files in the private home are modified.
    #[gtk::test]
    #[ignore = "requires a private GTK display and clipboard"]
    fn saved_profile_renames_and_deletes_from_gtk() {
        adw::init().unwrap();
        let home = tempfile::tempdir().unwrap();
        let service = Service::with_home(home.path().to_owned());
        let app = adw::Application::builder()
            .application_id("local.routeswitcher.ProfileTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::build(&app, service, &Options::default());
        ui.win.present();
        glib::MainContext::default()
            .block_on(async {
                ui.profiles();
                let d = visible(&ui, "Connection profiles").await?;
                let entry = descendant(&d, &|_: &gtk::Entry| true).ok_or("Missing name entry")?;
                entry.set_text("Studio");
                find_button(&d, "Save current setup")?.emit_clicked();
                until("new profile selected", || {
                    descendant(&ui.win, &|v: &gtk::Label| v.text() == "Profile: Studio").is_some()
                        && !ui.busy.get()
                })
                .await?;
                let list = visible(&ui, "Connection profiles").await?;
                let row = descendant(&list, &|r: &adw::ActionRow| r.title() == "Studio")
                    .ok_or("Saved profile absent")?;
                find_button(&row, "Active")?;
                find_button(&row, "Edit profile")?.emit_clicked();
                let editor = visible(&ui, "Edit profile").await?;
                let name =
                    descendant(&editor, &|_: &gtk::Entry| true).ok_or("Missing editor name")?;
                name.set_text("Gaming");
                find_button(&editor, "Save changes")?.emit_clicked();
                until("save error", || {
                    !ui.busy.get()
                        && ui
                            .win
                            .visible_dialog()
                            .is_some_and(|d| d.is::<adw::AlertDialog>())
                })
                .await?;
                ui.win.visible_dialog().unwrap().force_close();
                pause(250).await;
                check(
                    ui.win.visible_dialog().as_ref() == Some(&editor) && name.text() == "Gaming",
                    "Worker error discarded the open draft",
                )?;
                name.set_text("Studio II");
                find_button(&editor, "Save changes")?.emit_clicked();
                until("renamed active marker", || {
                    descendant(&ui.win, &|v: &gtk::Label| v.text() == "Profile: Studio II")
                        .is_some()
                        && !ui.busy.get()
                })
                .await?;
                let restarted = Service::with_home(home.path().to_owned());
                check(
                    restarted.active_profile().as_deref() == Some("Studio II"),
                    "Active profile failed to survive reopening",
                )?;
                let list = visible(&ui, "Connection profiles").await?;
                for target in ["Gaming", "Studio II"] {
                    let active_list = ui.win.visible_dialog().ok_or("Missing profile list")?;
                    let row = descendant(&active_list, &|r: &adw::ActionRow| r.title() == target)
                        .ok_or("Profile absent before deletion")?;
                    find_button(&row, "Delete profile")?.emit_clicked();
                    pause(220).await;
                    let confirmation = ui
                        .win
                        .visible_dialog()
                        .ok_or("Missing deletion confirmation")?;
                    find_button(&confirmation, "Delete")?.emit_clicked();
                    until("persisted deletion", || {
                        !ui.busy.get()
                            && ui.win.visible_dialog().is_some_and(|d| {
                                d.title() == "Connection profiles"
                                    && descendant(&d, &|r: &adw::ActionRow| r.title() == target)
                                        .is_none()
                            })
                    })
                    .await?;
                    check(
                        restarted.profiles()?[target].is_null(),
                        "Deleted profile reappeared",
                    )?;
                }
                drop(list);
                let current = ui
                    .win
                    .visible_dialog()
                    .ok_or("Missing final profile list")?;
                dismiss(&ui, &current).await?;
                ui.setup();
                let setup = visible(&ui, "Settings").await?;
                let restricted = std::fs::read_to_string("/proc/self/status")
                    .map_err(|e| e.to_string())?
                    .lines()
                    .any(|l| {
                        l.strip_prefix("NoNewPrivs:")
                            .is_some_and(|s| s.trim() == "1")
                    });
                if restricted {
                    check(
                        descendant(&setup, &|l: &gtk::Label| {
                            l.text().contains("NoNewPrivs")
                                && l.text().contains("normal desktop session")
                        })
                        .is_some(),
                        "Restricted setup omitted normal-session guidance",
                    )?;
                    let install = descendant(&setup, &|b: &gtk::Button| {
                        matches!(
                            b.label().as_deref(),
                            Some("Install helper" | "Update helper")
                        )
                    })
                    .ok_or("Missing installation control")?;
                    check(
                        !install.is_sensitive(),
                        "Restricted session offered elevation",
                    )?;
                }
                find_button(&setup, "Copy helper installation command")?.emit_clicked();
                let command = ui
                    .win
                    .clipboard()
                    .read_text_future()
                    .await
                    .map_err(|e| e.to_string())?
                    .ok_or("Missing native installation command")?;
                check(
                    command.contains("route-switcher-install")
                        && command.contains("--helper-only")
                        && command.contains("--source"),
                    "Installation command omitted native bundle source",
                )?;
                dismiss(&ui, &setup).await?;
                ui.show(route_switcher_core::demo_snapshot());
                ui.copy_report();
                until("redacted diagnostic report", || !ui.busy.get()).await?;
                let report = ui
                    .win
                    .clipboard()
                    .read_text_future()
                    .await
                    .map_err(|e| e.to_string())?
                    .ok_or("Missing diagnostic report")?;
                let parsed: serde_json::Value =
                    serde_json::from_str(&report).map_err(|e| e.to_string())?;
                check(
                    parsed["devices"].is_array()
                        && parsed["effective_vpn"] == true
                        && ["wlan0", "Home Wi-Fi", "192.168.", "proton0"]
                            .iter()
                            .all(|secret| !report.contains(secret)),
                    "Diagnostic copy failed to redact the fixture",
                )?;
                Ok::<(), String>(())
            })
            .unwrap();
        ui.win.close();
    }
    fn test_app(id: &str) -> adw::Application {
        adw::init().unwrap();
        adw::Application::builder()
            .application_id(id)
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build()
    }
    #[gtk::test]
    #[ignore = "requires a private GTK display"]
    fn closing_last_window_finishes_delayed_mutation() {
        use std::{
            cell::RefCell,
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
        };
        let app = test_app("local.routeswitcher.CloseTest");
        let home = tempfile::tempdir().unwrap();
        let marker = home.path().join("commit");
        let path = marker.clone();
        let svc = Service::with_home(home.path().to_owned());
        let state = Rc::new(RefCell::new(None));
        let ui_slot = state.clone();
        let requested = Rc::new(Cell::new(false));
        let requested_close = requested.clone();
        app.connect_activate(move |application| {
            let ui = Ui::build(application, svc.clone(), &Options::default());
            ui.win.present();
            let started = Arc::new(AtomicBool::new(false));
            let worker_started = started.clone();
            let requested_close = requested_close.clone();
            let commit_file = path.clone();
            let path = path.clone();
            ui.change(
                "Fixture mutation",
                move |_| {
                    worker_started.store(true, Ordering::Release);
                    std::thread::sleep(Duration::from_millis(650));
                    std::fs::write(path, "committed").map_err(|e| e.to_string())?;
                    Ok("Fixture committed".into())
                },
                |_| {},
            );
            let win = ui.win.downgrade();
            glib::timeout_add_local(Duration::from_millis(18), move || {
                if !started.load(Ordering::Acquire) {
                    return glib::ControlFlow::Continue;
                }
                requested_close.set(!commit_file.exists());
                win.upgrade().unwrap().close();
                glib::ControlFlow::Break
            });
            *ui_slot.borrow_mut() = Some(ui);
        });
        let app_weak = app.downgrade();
        let timeout = glib::timeout_add_local_once(Duration::from_secs(5), move || {
            if let Some(app) = app_weak.upgrade() {
                app.quit()
            }
        });
        let start = Instant::now();
        app.run_with_args(&["route-test"]);
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "Window failed to close after commit"
        );
        timeout.remove();
        assert!(
            requested.get(),
            "Close must be requested before the worker commits"
        );
        assert_eq!(
            std::fs::read_to_string(marker).ok().as_deref(),
            Some("committed"),
            "GTK exited before worker commit"
        );
    }
    #[gtk::test]
    #[ignore = "requires a private GTK display"]
    fn corrupt_rules_block_picker_and_preserve_profile_draft() {
        let app = test_app("local.routeswitcher.RulesTest");
        app.register(None::<&gio::Cancellable>).unwrap();
        let home = tempfile::tempdir().unwrap();
        let service = Service::with_home(home.path().to_owned());
        let file = service.paths.config.join("apps.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{broken").unwrap();
        let draft = json!({"require_vpn":false,"keep_apps":true,"mode":"wifi","apps":{"fixture.desktop":"ethernet"}});
        service
            .update_profile(
                "Gaming",
                "Gaming",
                "wifi",
                draft["apps"].clone(),
                false,
                true,
            )
            .unwrap();
        let ui = Ui::build(&app, service.clone(), &Options::default());
        ui.win.present();
        glib::MainContext::default()
            .block_on(async {
                ui.apps();
                until("rules read result", || {
                    !ui.busy.get() && ui.win.visible_dialog().is_some()
                })
                .await?;
                let dialog = ui.win.visible_dialog().unwrap();
                check(
                    dialog.is::<adw::AlertDialog>()
                        && find_button(&dialog, "Launch app with this connection").is_err(),
                    "Picker offered launch controls after a rules read failure",
                )?;
                dismiss(&ui, &dialog).await?;
                ui.editor("Gaming", &draft);
                let editor = visible(&ui, "Edit profile").await?;
                find_button(&editor, "Replace saved assignments with current setup")?
                    .emit_clicked();
                until("failed capture", || !ui.busy.get()).await?;
                let alert = ui.win.visible_dialog().unwrap();
                check(
                    alert.is::<adw::AlertDialog>(),
                    "Failed capture silently replaced draft",
                )?;
                alert.force_close();
                pause(220).await;
                let keep = descendant(&editor, &|c: &gtk::CheckButton| {
                    c.label().as_deref() == Some("Keep current app assignments when applying")
                })
                .ok_or("Missing keep setting")?;
                check(
                    keep.is_active()
                        && descendant(&editor, &|l: &gtk::Label| {
                            l.text() == "Saved app assignments: 1"
                        })
                        .is_some(),
                    "Failed capture changed draft options",
                )?;
                find_button(&editor, "Save changes")?.emit_clicked();
                let list = visible(&ui, "Connection profiles").await?;
                let saved = service.profiles()?;
                check(
                    saved["Gaming"]["apps"] == draft["apps"]
                        && saved["Gaming"]["keep_apps"] == true,
                    "Saving after a failed capture erased assignments",
                )?;
                check(
                    std::fs::read(&file).unwrap() == b"{broken",
                    "Read error overwrote the user's file",
                )?;
                dismiss(&ui, &list).await
            })
            .unwrap();
        ui.win.close();
    }
    #[gtk::test]
    #[ignore = "requires a private GTK display"]
    fn failed_refresh_stops_verified_flow_until_recovery() {
        let app = test_app("local.routeswitcher.RefreshTest");
        app.register(None::<&gio::Cancellable>).unwrap();
        let home = tempfile::tempdir().unwrap();
        let ui = Ui::build(
            &app,
            Service::with_home(home.path().to_owned()),
            &Options {
                demo: true,
                ..Options::default()
            },
        );
        ui.win.present();
        glib::MainContext::default()
            .block_on(async {
                until("mapped test flow", || ui.flow.widget.is_mapped()).await?;
                let settings = ui.win.settings();
                let old = settings.is_gtk_enable_animations();
                settings.set_gtk_enable_animations(true);
                let mut success = route_switcher_core::demo_snapshot();
                success["checked_at"] = "2026-01-15T10:00:00Z".into();
                let ok = || {
                    (
                        success.clone(),
                        crate::ui::demo_helper(),
                        Some("Preview".into()),
                    )
                };
                Ui::finish_refresh(&ui, Ok(ok()));
                check(ui.flow.animating(), "Verified fixture failed to animate")?;
                ui.worker(
                    |_, _| Err("Fixture read failed".to_owned()),
                    Ui::finish_refresh,
                );
                until("failure was presented", || !ui.busy.get()).await?;
                check(
                    !ui.flow.animating()
                        && ui.flow.paths().iter().all(|p| !p.active)
                        && ui.data.borrow()["effective"]["vpn"] != true,
                    "Failed refresh kept the previous VPN route live",
                )?;
                check(
                    descendant(&ui.win, &|l: &gtk::Label| {
                        l.text() == "○ Internet unverified"
                    })
                    .is_some(),
                    "Internet badge stayed online",
                )?;
                check(
                    descendant(&ui.win, &|l: &gtk::Label| {
                        l.text() == "Internet routed through VPN"
                    })
                    .is_none(),
                    "Previous VPN title survived refresh failure",
                )?;
                check(
                    descendant(&ui.win, &|l: &gtk::Label| {
                        l.tooltip_text()
                            .is_some_and(|t| t.contains("2026-01-15T10:00:00Z"))
                    })
                    .is_some(),
                    "Last successful observation time was lost",
                )?;
                check(
                    descendant(&ui.win, &|l: &gtk::Label| l.text().contains("Home Wi-Fi"))
                        .is_none(),
                    "Previous live details remained visible",
                )?;
                Ui::finish_refresh(&ui, Ok(ok()));
                check(
                    ui.flow.animating() && ui.data.borrow()["effective"]["vpn"] == true,
                    "Successful refresh failed to restore verified flow",
                )?;
                settings.set_gtk_enable_animations(old);
                Ok::<(), String>(())
            })
            .unwrap();
        ui.win.close();
    }
    #[gtk::test]
    #[ignore = "requires a private GTK display and clipboard"]
    fn failed_refresh_copies_timestamped_redacted_history() {
        let app = test_app("local.routeswitcher.HistoryTest");
        app.register(None::<&gio::Cancellable>).unwrap();
        let home = tempfile::tempdir().unwrap();
        let ui = Ui::build(
            &app,
            Service::with_home(home.path().to_owned()),
            &Options::default(),
        );
        ui.win.present();
        glib::MainContext::default()
            .block_on(async {
                until("mapped clipboard test window", || ui.win.is_mapped()).await?;
                pause(120).await;
                let mut observed = route_switcher_core::demo_snapshot();
                observed["checked_at"] = "2026-02-01T10:00:00Z".into();
                Ui::finish_refresh(&ui, Ok((observed.clone(), crate::ui::demo_helper(), None)));
                for _ in 0..2 {
                    Ui::finish_refresh(&ui, Err("Fixture failed".into()));
                }
                ui.win.clipboard().set_text("untouched");
                let initial = ui
                    .win
                    .clipboard()
                    .read_text_future()
                    .await
                    .map_err(|e| e.to_string())?;
                check(
                    initial.as_deref() == Some("untouched"),
                    "Private clipboard did not accept the test selection",
                )?;
                find_button(&ui.win, "Copy diagnostic report")?.emit_clicked();
                until("copied historical report", || !ui.busy.get()).await?;
                let report = ui
                    .win
                    .clipboard()
                    .read_text_future()
                    .await
                    .map_err(|e| e.to_string())?
                    .ok_or("Missing report")?;
                check(
                    report != "untouched",
                    "Copy after a failed refresh left the clipboard untouched",
                )?;
                let data: serde_json::Value =
                    serde_json::from_str(&report).map_err(|e| e.to_string())?;
                check(
                    data["network_observation_status"] == "stale"
                        && data["checked_at"] == "2026-02-01T10:00:00Z"
                        && data["effective_vpn"] == true,
                    &format!(
                        "Historical diagnostic fields: status {}, timestamp {}, VPN {}",
                        data["network_observation_status"],
                        data["checked_at"],
                        data["effective_vpn"]
                    ),
                )?;
                check(
                    ["Home Wi-Fi", "192.168.", "wlan0", "proton0"]
                        .iter()
                        .all(|secret| !report.contains(secret)),
                    "Historical diagnostic report included a private identifier",
                )?;
                check(
                    !ui.flow.animating() && ui.data.borrow().is_null(),
                    "Copying history restored a stale route to the UI",
                )?;
                observed["checked_at"] = "2026-02-01T10:05:00Z".into();
                Ui::finish_refresh(&ui, Ok((observed, crate::ui::demo_helper(), None)));
                ui.copy_report();
                until("fresh report", || !ui.busy.get()).await?;
                let copy = ui
                    .win
                    .clipboard()
                    .read_text_future()
                    .await
                    .map_err(|e| e.to_string())?
                    .ok_or("Missing current report")?;
                let current: serde_json::Value =
                    serde_json::from_str(&copy).map_err(|e| e.to_string())?;
                check(
                    current["network_observation_status"] != "stale"
                        && current["checked_at"] == "2026-02-01T10:05:00Z",
                    "Recovered snapshot still copied old history",
                )?;
                Ok::<(), String>(())
            })
            .unwrap();
        ui.win.close();
    }
    #[gtk::test]
    #[ignore = "requires a private GTK display"]
    fn initial_refresh_failure_waits_for_observed_helper_state() {
        let app = test_app("local.routeswitcher.HelperObservationTest");
        app.register(None::<&gio::Cancellable>).unwrap();
        let home = tempfile::tempdir().unwrap();
        let ui = Ui::build(
            &app,
            Service::with_home(home.path().to_owned()),
            &Options::default(),
        );
        ui.win.present();
        let banner = descendant(&ui.win, &|_: &adw::Banner| true).unwrap();
        Ui::finish_refresh(&ui, Err("First read failed".into()));
        assert!(
            !banner.is_revealed(),
            "Initial failed refresh advertised an unobserved helper requirement"
        );
        let snapshot = route_switcher_core::demo_snapshot();
        Ui::finish_refresh(&ui, Ok((snapshot.clone(), crate::ui::demo_helper(), None)));
        assert!(banner.is_revealed() && banner.title().contains("installation"));
        Ui::finish_refresh(&ui, Err("Later read failed".into()));
        assert!(
            banner.is_revealed(),
            "A failed network read erased the known helper requirement"
        );
        Ui::finish_refresh(
            &ui,
            Ok((
                snapshot,
                json!({"current":true,"authorization_available":true}),
                None,
            )),
        );
        assert!(
            !banner.is_revealed(),
            "Current helper still advertised installation"
        );
        ui.win.close();
    }
}
