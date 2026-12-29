use crate::{Options, flow::Flow};
use adw::prelude::*;
use gtk::{
    Orientation::{Horizontal, Vertical},
    gdk, gio, glib,
};
use route_switcher_core::{Failover, Service, demo_snapshot};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
pub fn rows<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    v[k].as_array().into_iter().flatten()
}
pub fn row_for<'a>(data: &'a Value, kind: &str) -> &'a Value {
    let matching = || rows(data, "devices").filter(|r| r["type"] == kind);
    matching()
        .find(|r| r["state"] == "connected")
        .or_else(|| matching().next())
        .unwrap_or(&Value::Null)
}
pub fn toggle_class(w: &impl IsA<gtk::Widget>, name: &str, on: bool) {
    if on {
        w.add_css_class(name)
    } else {
        w.remove_css_class(name)
    }
}
pub fn label(s: &str, class: &str) -> gtk::Label {
    let w = gtk::Label::builder().label(s).xalign(0.).wrap(true).build();
    if !class.is_empty() {
        w.add_css_class(class);
    }
    w
}
pub fn margin(w: &impl IsA<gtk::Widget>, n: i32) {
    w.set_margin_start(n);
    w.set_margin_end(n);
    w.set_margin_top(n);
    w.set_margin_bottom(n);
}
pub fn button(s: &str) -> gtk::Button {
    gtk::Button::with_label(s)
}
pub fn icon_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tip));
    b
}
fn panel() -> gtk::Box {
    let b = gtk::Box::new(Vertical, 10);
    b.add_css_class("panel");
    b
}
/// Without the desktop portal's appearance interface libadwaita cannot see the
/// system scheme and stays light; mirror GNOME's own setting in that case.
fn follow_gsettings(style: &adw::StyleManager, requested: adw::ColorScheme) {
    if requested != adw::ColorScheme::Default || style.system_supports_color_schemes() {
        return;
    }
    let schema = "org.gnome.desktop.interface";
    let Some(source) = gio::SettingsSchemaSource::default() else {
        return;
    };
    if source.lookup(schema, true).is_none() {
        return;
    }
    let settings = gio::Settings::new(schema);
    let style = style.clone();
    let apply = move |s: &gio::Settings| {
        style.set_color_scheme(match s.string("color-scheme").as_str() {
            "prefer-dark" => adw::ColorScheme::PreferDark,
            "prefer-light" => adw::ColorScheme::PreferLight,
            _ => adw::ColorScheme::Default,
        });
    };
    apply(&settings);
    settings.connect_changed(Some("color-scheme"), move |s, _| apply(s));
    // Keep the watcher alive for the whole process.
    std::mem::forget(settings);
}
fn css(app: &adw::Application, opts: &Options) {
    let style = app.style_manager();
    style.set_color_scheme(opts.theme.scheme());
    follow_gsettings(&style, opts.theme.scheme());
    let display = gdk::Display::default().expect("GTK display");
    let native = gtk::CssProvider::new();
    native.load_from_resource("/org/gnome/Adwaita/styles/gtk.css");
    let custom = gtk::CssProvider::new();
    custom.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(
        &display,
        &native,
        gtk::STYLE_PROVIDER_PRIORITY_USER + 1,
    );
    gtk::style_context_add_provider_for_display(
        &display,
        &custom,
        gtk::STYLE_PROVIDER_PRIORITY_USER + 2,
    );
    let palette = move |s: &adw::StyleManager| {
        let scheme = if s.is_dark() {
            gtk::InterfaceColorScheme::Dark
        } else {
            gtk::InterfaceColorScheme::Light
        };
        native.set_prefers_color_scheme(scheme);
        custom.set_prefers_color_scheme(scheme);
    };
    palette(&style);
    style.connect_dark_notify(palette);
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("assets/icons")))
    {
        let theme = gtk::IconTheme::for_display(&display);
        theme.add_search_path(&dir);
        theme.add_search_path(dir.join("hicolor"));
    }
    gtk::Window::set_default_icon_name("local.routeswitcher.App");
}
struct Adapter {
    button: gtk::Button,
    detail: gtk::Label,
    status: gtk::Label,
    badge: gtk::Label,
}
impl Adapter {
    fn new(name: &str, icon: &str) -> Self {
        let button = gtk::Button::new();
        button.add_css_class("connection");
        let line = gtk::Box::new(Horizontal, 10);
        let image = gtk::Image::from_icon_name(icon);
        image.add_css_class("icon-tile");
        line.append(&image);
        let copy = gtk::Box::new(Vertical, 3);
        copy.set_hexpand(true);
        copy.append(&label(name, "connection-title"));
        let detail = label("Checking…", "dim-label");
        let status = label("", "status-line");
        status.add_css_class("dim-label");
        for w in [&detail, &status] {
            w.set_max_width_chars(23);
            copy.append(w);
        }
        line.append(&copy);
        let badge = label("—", "badge");
        badge.set_valign(gtk::Align::Center);
        line.append(&badge);
        button.set_child(Some(&line));
        Self {
            button,
            detail,
            status,
            badge,
        }
    }
    fn update(&self, d: &Value, kind: &str) {
        let r = row_for(d, kind);
        let connected = r["state"] == "connected";
        self.detail.set_text(if d.is_null() {
            "Connection status unknown"
        } else if connected {
            text(r, "connection")
        } else if r.is_null() {
            "No adapter detected"
        } else {
            text(r, "state")
        });
        let mut items = vec![];
        if kind == "ethernet" && !r.is_null() {
            items.push(match r["carrier"].as_bool() {
                Some(true) => "Cable connected",
                Some(false) => "Cable unplugged",
                None => "Cable status unknown",
            });
        }
        if r["carrier"] != false && r["addresses"].as_array().is_some_and(|a| !a.is_empty()) {
            items.push("LAN available");
        }
        if !r.is_null() {
            items.push(match text(r, "connectivity") {
                "full" => "Internet available",
                "none" => "No internet reported",
                "portal" => "Sign-in required",
                "limited" => "Internet limited",
                _ => "Internet unverified",
            });
        }
        self.status.set_text(&items.join(" · "));
        let selected = d["mode"] == kind || d["mode"] == "balance";
        self.badge.set_text(if d.is_null() {
            "Unverified"
        } else if selected {
            "Preferred"
        } else if connected {
            "Connected"
        } else {
            "Offline"
        });
        toggle_class(&self.button, "selected", selected);
        toggle_class(&self.badge, "preferred", selected);
    }
}
pub struct Ui {
    pub win: adw::ApplicationWindow,
    pub flow: Rc<Flow>,
    pub busy: Cell<bool>,
    pub(super) observing: Cell<bool>,
    failover: Cell<Option<Failover>>,
    revision: Cell<u64>,
    pub demo: bool,
    pub service: Service,
    pub data: RefCell<Value>,
    diagnostic_history: RefCell<Option<Value>>,
    pub helper: RefCell<Value>,
    guards: RefCell<Vec<glib::WeakRef<gtk::Widget>>>,
    toast: adw::ToastOverlay,
    banner: adw::Banner,
    profile: gtk::Label,
    status: gtk::Label,
    summary: gtk::Label,
    default_chip: gtk::Label,
    adapters: [Adapter; 2],
    vpn_title: gtk::Label,
    vpn_icon: gtk::Image,
    vpn_detail: gtk::Label,
    preference: gtk::Label,
    details: gtk::Label,
    pub info: gtk::Revealer,
    message: gtk::Label,
    spinner: gtk::Spinner,
    progress: gtk::Box,
    updated: gtk::Label,
    pub speed: gtk::Label,
    pub direction: gtk::DropDown,
    pub panel_status: gtk::Label,
    pub monitor: RefCell<Option<Rc<crate::monitor::Monitor>>>,
}
impl Ui {
    pub fn build(app: &adw::Application, service: Service, opts: &Options) -> Rc<Self> {
        css(app, opts);
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("Route Switcher")
            .default_width(940)
            .default_height(940)
            .build();
        win.add_css_class("route-switcher");
        win.set_size_request(390, 450);
        let toolbar = adw::ToolbarView::new();
        win.set_content(Some(&toolbar));
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new(
            "Route Switcher",
            "Connection preferences",
        )));
        toolbar.add_top_bar(&header);
        let refresh = button("Refresh");
        refresh.set_tooltip_text(Some("Refresh connections (Ctrl+R)"));
        header.pack_start(&refresh);
        let setup = icon_button(
            "preferences-system-symbolic",
            "Settings: updates and system helper",
        );
        header.pack_end(&setup);
        let firewall = button("Firewall");
        header.pack_start(&firewall);
        let toggle = gtk::ToggleButton::builder()
            .icon_name("dialog-information-symbolic")
            .tooltip_text("Show connection information")
            .build();
        header.pack_end(&toggle);
        let menu = gtk::MenuButton::builder()
            .icon_name("weather-clear-night-symbolic")
            .tooltip_text("Appearance and About")
            .build();
        header.pack_end(&menu);
        let restore = icon_button("edit-undo-symbolic", "Restore saved connection priorities");
        header.pack_end(&restore);
        let pop = gtk::Popover::new();
        let box_ = gtk::Box::new(Vertical, 6);
        margin(&box_, 12);
        box_.append(&label("Appearance", "heading"));
        let mut group = None;
        for (s, scheme) in [
            ("Follow system", adw::ColorScheme::Default),
            ("Light", adw::ColorScheme::ForceLight),
            ("Dark", adw::ColorScheme::ForceDark),
        ] {
            let check = gtk::CheckButton::with_label(s);
            check.set_group(group.as_ref());
            if group.is_none() {
                group = Some(check.clone());
            }
            check.set_active(scheme == app.style_manager().color_scheme());
            check.connect_toggled(move |b| {
                if b.is_active() {
                    adw::StyleManager::default().set_color_scheme(scheme)
                }
            });
            box_.append(&check);
        }
        box_.append(&label("Accent color follows your system.", "dim-label"));
        let tray_menu = gtk::MenuButton::builder()
            .label("Tray settings")
            .tooltip_text("Native GNOME top bar speed indicator settings")
            .build();
        let tray_pop = gtk::Popover::new();
        let tray_box = gtk::Box::new(Vertical, 8);
        margin(&tray_box, 16);
        tray_box.append(&label("Tray settings", "heading"));
        tray_box.append(&label("Top bar speed", "dim-label"));
        let speed = label("—", "title-2");
        tray_box.append(&speed);
        let direction = gtk::DropDown::from_strings(&["Download", "Upload"]);
        direction.set_tooltip_text(Some("Speed shown in the GNOME top bar"));
        tray_box.append(&direction);
        let panel_status = label("Open the app to connect its GNOME indicator.", "dim-label");
        panel_status.set_max_width_chars(32);
        tray_box.append(&panel_status);
        let install_panel = button("Install top bar indicator…");
        tray_box.append(&install_panel);
        let hint = label(
            "Updates every second. Physical adapter traffic includes local transfers. VPN traffic is counted once.",
            "dim-label",
        );
        hint.set_max_width_chars(32);
        tray_box.append(&hint);
        tray_pop.set_child(Some(&tray_box));
        tray_menu.set_popover(Some(&tray_pop));
        let quit = button("Quit Route Switcher");
        box_.append(&quit);
        box_.append(&gtk::Separator::new(Horizontal));
        let about = button("About Route Switcher");
        box_.append(&about);
        pop.set_child(Some(&box_));
        menu.set_popover(Some(&pop));
        let toast = adw::ToastOverlay::new();
        toolbar.set_content(Some(&toast));
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        toast.set_child(Some(&scroll));
        let clamp = adw::Clamp::builder()
            .maximum_size(1060)
            .tightening_threshold(850)
            .build();
        scroll.set_child(Some(&clamp));
        let content = gtk::Box::new(Vertical, 16);
        margin(&content, 24);
        clamp.set_child(Some(&content));
        let hero = gtk::Box::new(Vertical, 3);
        hero.append(&label("Internet connection", "hero-title"));
        hero.append(&label(
            "Choose a preferred connection. Keep both connected.",
            "dim-label",
        ));
        content.append(&hero);
        let line = gtk::Box::new(Horizontal, 12);
        let profile = label("Reading saved profile…", "dim-label");
        profile.set_hexpand(true);
        line.append(&profile);
        line.append(&tray_menu);
        let profiles = button("Profiles…");
        line.append(&profiles);
        let split = button("Split tunnel…");
        line.append(&split);
        let decky = button("Decky plugin…");
        line.append(&decky);
        content.append(&line);
        let banner = adw::Banner::new("Checking system helper…");
        banner.set_button_label(Some("Set up"));
        content.append(&banner);
        let flow_header = gtk::Box::new(Horizontal, 8);
        let caption = label("Connection overview", "dim-label");
        caption.set_hexpand(true);
        let overview_heading = gtk::Box::new(Vertical, 3);
        overview_heading.set_hexpand(true);
        overview_heading.append(&caption);
        let updated = label("Waiting for a connection check", "status-line");
        updated.add_css_class("dim-label");
        overview_heading.append(&updated);
        flow_header.append(&overview_heading);
        let status = label("Checking…", "flow-status");
        status.set_wrap(false);
        status.set_valign(gtk::Align::Center);
        flow_header.append(&status);
        content.append(&flow_header);
        let flow = Flow::new();
        content.append(&flow.widget);
        let summary = label("Reading internet route…", "route-summary");
        summary.set_selectable(true);
        let route_line = gtk::Box::new(Horizontal, 8);
        route_line.append(&summary);
        let default_chip = label("System default", "default-chip");
        default_chip.set_wrap(false);
        default_chip.set_valign(gtk::Align::Center);
        default_chip.set_visible(false);
        route_line.append(&default_chip);
        content.append(&route_line);
        let panels = gtk::Box::new(Horizontal, 14);
        panels.set_homogeneous(true);
        content.append(&panels);
        let left = panel();
        panels.append(&left);
        left.append(&label("Internet preference", "heading"));
        let adapters = [
            Adapter::new("Wi-Fi", "network-wireless-symbolic"),
            Adapter::new("Ethernet", "network-wired-symbolic"),
        ];
        for a in &adapters {
            left.append(&a.button);
        }
        let preference = label("Reading saved priorities…", "dim-label");
        left.append(&preference);
        let right = panel();
        panels.append(&right);
        let vpn_head = gtk::Box::new(Horizontal, 10);
        let vpn_icon = gtk::Image::from_icon_name("network-vpn-symbolic");
        vpn_icon.add_css_class("icon-tile");
        vpn_head.append(&vpn_icon);
        let vpn_text = gtk::Box::new(Vertical, 3);
        let vpn_title = label("Checking VPN", "heading");
        let vpn_detail = label("Reading connection status…", "dim-label");
        vpn_text.append(&vpn_title);
        vpn_text.append(&vpn_detail);
        vpn_head.append(&vpn_text);
        right.append(&vpn_head);
        right.append(&gtk::Separator::new(Horizontal));
        right.append(&label("Combine connections", "heading"));
        right.append(&label(
            "Use Wi-Fi and Ethernet together. No extra software or subscription.",
            "dim-label",
        ));
        let combine = button("Combine both for speed…");
        let apps = button("Choose connection by app…");
        right.append(&combine);
        right.append(&apps);
        let info = gtk::Revealer::new();
        info.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        let ib = panel();
        let ih = gtk::Box::new(Horizontal, 8);
        let it = label("Connection information", "heading");
        it.set_hexpand(true);
        ih.append(&it);
        let copy = button("Copy diagnostic report");
        ih.append(&copy);
        ib.append(&ih);
        ib.append(&label(
            "Live devices reported by NetworkManager",
            "dim-label",
        ));
        let details = gtk::Label::new(None);
        details.set_xalign(0.);
        details.set_selectable(true);
        details.add_css_class("detail-table");
        let dscroll = gtk::ScrolledWindow::builder()
            .min_content_height(145)
            .child(&details)
            .build();
        ib.append(&dscroll);
        info.set_child(Some(&ib));
        content.append(&info);
        let progress = gtk::Box::new(Horizontal, 8);
        let spinner = gtk::Spinner::new();
        progress.append(&spinner);
        let message = label("Reading connections…", "dim-label");
        progress.append(&message);
        let weak_progress = progress.downgrade();
        let weak_spinner = spinner.downgrade();
        message.connect_label_notify(move |message| {
            if let (Some(progress), Some(spinner)) =
                (weak_progress.upgrade(), weak_spinner.upgrade())
            {
                progress.set_visible(spinner.is_spinning() || !message.text().is_empty());
            }
        });
        content.append(&progress);
        let bp = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 760px").unwrap());
        for w in [&panels, &flow.layout] {
            bp.add_setter(w, "orientation", Some(&Vertical.to_value()));
        }
        bp.add_setter(&panels, "homogeneous", Some(&false.to_value()));
        win.add_breakpoint(bp);
        let ui = Rc::new(Self {
            win,
            flow,
            service,
            demo: opts.demo,
            busy: Cell::new(false),
            observing: Cell::new(false),
            failover: Cell::new(Some(Failover::default())),
            revision: Cell::new(0),
            data: RefCell::default(),
            diagnostic_history: RefCell::default(),
            helper: RefCell::default(),
            guards: RefCell::default(),
            toast,
            banner,
            profile,
            status,
            summary,
            default_chip,
            adapters,
            vpn_title,
            vpn_icon,
            vpn_detail,
            preference,
            details,
            info,
            message,
            spinner,
            progress,
            updated,
            speed,
            direction,
            panel_status,
            monitor: RefCell::default(),
        });
        for (b, f) in [
            (&refresh, Ui::refresh as fn(&Rc<Ui>)),
            (&setup, Ui::setup),
            (&firewall, Ui::firewall),
            (&profiles, Ui::profiles),
            (&split, Ui::split),
            (&decky, Ui::decky),
            (&apps, Ui::apps),
            (&combine, Ui::combine),
            (&copy, Ui::copy_report),
            (&about, Ui::about),
        ] {
            ui.click(b, f);
        }
        ui.click(&restore, |u| u.apply("restore"));
        ui.click(&install_panel, crate::monitor::install_panel);
        let weak_app = app.downgrade();
        ui.click(&quit, move |_| {
            if let Some(app) = weak_app.upgrade() {
                app.quit();
            }
        });
        for (idx, mode) in ["wifi", "ethernet"].into_iter().enumerate() {
            ui.click(&ui.adapters[idx].button, move |u| u.apply(mode));
        }
        let weak = Rc::downgrade(&ui);
        ui.banner.connect_button_clicked(move |_| {
            if let Some(u) = weak.upgrade() {
                u.setup()
            }
        });
        ui.guard(&ui.banner);
        toggle
            .bind_property("active", &ui.info, "reveal-child")
            .sync_create()
            .build();
        let action = gio::SimpleAction::new("refresh", None);
        let weak = Rc::downgrade(&ui);
        action.connect_activate(move |_, _| {
            if let Some(u) = weak.upgrade() {
                u.refresh()
            }
        });
        ui.win.add_action(&action);
        app.set_accels_for_action("win.refresh", &["<Primary>r"]);
        let weak = Rc::downgrade(&ui);
        glib::timeout_add_seconds_local(10, move || {
            let Some(u) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !u.demo && u.win.visible_dialog().is_none() {
                u.refresh_background();
            }
            glib::ControlFlow::Continue
        });
        if !ui.demo {
            let weak = Rc::downgrade(&ui);
            glib::timeout_add_seconds_local(5, move || {
                let Some(u) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                u.failover_tick();
                glib::ControlFlow::Continue
            });
        }
        ui
    }
    // The state is absent while a tick runs, so slow pings never overlap.
    fn failover_tick(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let Some(mut state) = self.failover.take() else {
            return;
        };
        let service = self.service.clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let outcome = service.failover_tick(&mut state);
                (state, outcome)
            })
            .await;
            let Some(u) = weak.upgrade() else { return };
            let (state, outcome) = result.unwrap_or_else(|_| (Failover::default(), Ok(None)));
            u.failover.set(Some(state));
            // Errors here are transient and retried on the next tick.
            if let Ok(Some(message)) = outcome {
                u.notice(&message);
                u.refresh_background();
            }
        });
    }
    pub fn click(self: &Rc<Self>, b: &gtk::Button, cb: impl Fn(&Rc<Self>) + 'static) {
        let weak = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(u) = weak.upgrade() {
                cb(&u)
            }
        });
        self.guard(b);
    }
    pub fn guard(&self, w: &impl IsA<gtk::Widget>) {
        self.guards
            .borrow_mut()
            .push(w.upcast_ref::<gtk::Widget>().downgrade());
    }
    fn set_busy(&self, on: bool) {
        self.busy.set(on);
        if on {
            self.revision.set(self.revision.get().wrapping_add(1));
        }
        self.spinner.set_spinning(on);
        self.spinner.set_visible(on);
        self.progress
            .set_visible(on || !self.message.text().is_empty());
        self.guards.borrow_mut().retain(|weak| {
            if let Some(w) = weak.upgrade() {
                w.set_sensitive(!on);
                true
            } else {
                false
            }
        });
    }
    pub fn set_profile_name(&self, name: Option<&str>) {
        self.profile
            .set_text(&format!("Profile: {}", name.unwrap_or("Custom / system")));
    }
    pub fn notice(&self, msg: &str) {
        self.toast.add_toast(adw::Toast::new(msg));
    }
    pub fn preview(&self) -> bool {
        if self.demo {
            self.notice("Read-only preview · changes and launches are disabled");
        }
        self.demo
    }
    pub fn error(self: &Rc<Self>, msg: &str) {
        self.message.set_text(msg);
        self.message.add_css_class("error");
        let d = adw::AlertDialog::builder()
            .heading("Action could not be completed")
            .body(msg)
            .build();
        d.add_response("close", "Close");
        d.add_response("report", "Copy diagnostic report");
        d.set_close_response("close");
        let weak = Rc::downgrade(self);
        d.connect_response(Some("report"), move |_, _| {
            if let Some(u) = weak.upgrade() {
                u.copy_report()
            }
        });
        d.present(Some(&self.win));
    }
    pub fn worker<T: Send + 'static>(
        self: &Rc<Self>,
        work: impl FnOnce(Service, bool) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&Rc<Self>, Result<T, String>) + 'static,
    ) {
        if self.busy.get() {
            self.notice("A connection update is in progress");
            return;
        }
        self.set_busy(true);
        let svc = self.service.clone();
        let demo = self.demo;
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || work(svc, demo))
                .await
                .unwrap_or_else(|_| Err("The background task ended unexpectedly.".into()));
            if let Some(u) = weak.upgrade() {
                u.set_busy(false);
                done(&u, result);
            }
        });
    }
    // Keep the last window registered until the worker has committed or rolled back.
    pub fn mutation<T: Send + 'static>(
        self: &Rc<Self>,
        work: impl FnOnce(Service) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&Rc<Self>, Result<T, String>) + 'static,
    ) {
        if self.busy.get() || self.preview() {
            return;
        }
        let requested = Rc::new(Cell::new(false));
        let closing = requested.clone();
        let handler = self.win.connect_close_request(move |_| {
            closing.set(true);
            glib::Propagation::Stop
        });
        self.worker(
            move |s, _| work(s),
            move |ui, result| {
                ui.win.disconnect(handler);
                if requested.get() {
                    ui.win.close();
                } else {
                    done(ui, result);
                }
            },
        );
    }
    pub fn change(
        self: &Rc<Self>,
        note: &str,
        work: impl FnOnce(Service) -> Result<String, String> + Send + 'static,
        done: impl FnOnce(&Rc<Self>) + 'static,
    ) {
        if self.preview() || self.busy.get() {
            return;
        }
        self.message.remove_css_class("error");
        self.message.set_text(note);
        self.mutation(work, move |u, r| match r {
            Ok(msg) => {
                u.message.set_text(&msg);
                u.notice(&msg);
                done(u);
            }
            Err(e) => u.error(&e),
        });
    }
    fn apply(self: &Rc<Self>, mode: &'static str) {
        self.change(
            "Applying connection preference…",
            move |s| s.apply(mode),
            Ui::refresh,
        );
    }
    fn read_snapshot(s: Service, demo: bool) -> Result<(Value, Value, Option<String>), String> {
        let data = if demo { demo_snapshot() } else { s.snapshot()? };
        let helper = if demo {
            demo_helper()
        } else {
            s.helper_status()
        };
        let profile = if demo {
            Some("Preview".into())
        } else {
            s.active_profile()
        };
        Ok((data, helper, profile))
    }
    // Observations never change control sensitivity or show foreground progress.
    // A foreground worker invalidates any older observation before it can publish.
    pub(super) fn observe<T: Send + 'static>(
        self: &Rc<Self>,
        work: impl FnOnce(Service, bool) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&Rc<Self>, Result<T, String>) + 'static,
    ) {
        if self.busy.get() || self.observing.replace(true) {
            return;
        }
        let revision = self.revision.get();
        let service = self.service.clone();
        let demo = self.demo;
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || work(service, demo))
                .await
                .unwrap_or_else(|_| Err("The connection observation ended unexpectedly.".into()));
            if let Some(u) = weak.upgrade() {
                u.observing.set(false);
                if !u.busy.get() && u.revision.get() == revision {
                    done(&u, result);
                }
            }
        });
    }
    pub(super) fn refresh_background(self: &Rc<Self>) {
        self.observe(Self::read_snapshot, Self::finish_refresh);
    }
    pub fn refresh(self: &Rc<Self>) {
        if !self.busy.get() {
            self.worker(Self::read_snapshot, Self::finish_refresh);
        }
    }
    pub(super) fn finish_refresh(u: &Rc<Self>, r: Result<(Value, Value, Option<String>), String>) {
        match r {
            Ok((d, h, p)) => {
                u.banner.set_title(if h["current"] == false {
                    "Per-app routing helper needs installation or update"
                } else {
                    "Per-app authorization unavailable in this session"
                });
                u.banner.set_revealed(
                    !u.demo && (h["current"] == false || h["authorization_available"] == false),
                );
                *u.helper.borrow_mut() = h;
                u.profile.set_text(&format!(
                    "Profile: {}",
                    p.as_deref().unwrap_or("Custom / system")
                ));
                u.show(d);
                if u.message.text() == "Reading connections…"
                    || u.message.text().starts_with("Could not read connections")
                {
                    u.message.remove_css_class("error");
                    u.message
                        .set_text(if u.demo { "Read-only preview" } else { "" });
                }
            }
            Err(e) => {
                u.show(Value::Null);
                u.profile.set_text("Profile unverified");
                u.message
                    .set_text(&format!("Could not read connections: {e}"));
                u.message.add_css_class("error");
            }
        }
    }
    pub fn show(&self, d: Value) {
        self.flow.update(&d);
        let h = self.helper.borrow();
        let e = &d["effective"];
        let online = d["internet"] == "full";
        self.status.set_text(match text(&d, "internet") {
            "full" => "● Online",
            "none" => "○ Offline",
            "portal" => "○ Sign-in required",
            "limited" => "○ Limited",
            _ => "○ Internet unverified",
        });
        toggle_class(&self.status, "online", online);
        self.summary
            .set_text(e["text"].as_str().unwrap_or("Internet route unverified"));
        self.default_chip
            .set_visible(d["mode"] == "system" && d["mix"] != true);
        for (idx, key) in ["wifi", "ethernet"].into_iter().enumerate() {
            self.adapters[idx].update(&d, key);
        }
        let skipped = rows(&d, "dropped")
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let partial = d["mix"] == true && d["mode"] != "balance";
        self.preference.set_text(&match text(&d, "mode") {
            _ if partial && !skipped.is_empty() => {
                format!("Combining is on, but {skipped} is skipped until it responds.")
            }
            _ if partial => "Combining is on, but the combined route is not active.".into(),
            "wifi" => "Wi-Fi is preferred. Ethernet stays connected for local devices.".into(),
            "ethernet" => "Ethernet is preferred. Wi-Fi stays connected for local devices.".into(),
            "balance" => "Wi-Fi and Ethernet are combined for new connections.".into(),
            "system" => "Using your system’s saved connection priorities.".into(),
            _ => "Connection preference unverified.".into(),
        });
        let (title, description, icon) = if e["vpn"] == true {
            (
                "Internet routed through VPN",
                format!(
                    "{} · IPv4 route verified. Local access depends on your VPN settings.",
                    text(e, "device")
                ),
                "network-vpn-symbolic",
            )
        } else if d["mix"] == true {
            (
                if partial {
                    "Combining: a link is skipped"
                } else {
                    "Wi-Fi + Ethernet combined"
                },
                if !partial {
                    "New connections are shared between both links.".into()
                } else if skipped.is_empty() {
                    "The combined route is not active.".into()
                } else {
                    format!("{skipped} is skipped. Traffic uses the other link.")
                },
                "network-transmit-receive-symbolic",
            )
        } else if e["device"].is_string() {
            let other: Vec<_> = rows(&d, "tunnels")
                .map(|t| t["connection"].as_str().unwrap_or(text(t, "device")))
                .collect();
            let note = if other.is_empty() {
                "Other adapters remain available for local networks.".into()
            } else {
                format!(
                    "Other connected tunnels: {}. Internet uses the physical adapter.",
                    other.join(", ")
                )
            };
            (
                "Direct internet connection",
                note,
                "network-transmit-receive-symbolic",
            )
        } else {
            (
                "Internet route unverified",
                "Refresh to check the current IPv4 route.".into(),
                "network-offline-symbolic",
            )
        };
        self.vpn_title.set_text(title);
        self.vpn_detail.set_text(&description);
        self.vpn_icon.set_icon_name(Some(icon));
        if d.is_null() {
            self.updated.set_text("Update failed · refresh to retry");
            let previous = self.data.take();
            if !previous.is_null() {
                self.diagnostic_history.replace(Some(previous));
            }
            self.details
                .set_text("Connection information unavailable. Refresh to try again.");
        } else {
            self.details.set_text(&format!(
                "{}\n\n{}\nHelper: {}\n{}",
                text(&d, "details"),
                text(e, "text"),
                if h["current"] == true {
                    "current"
                } else {
                    "setup required"
                },
                text(&h, "reason")
            ));
            self.updated.set_text(&match d["checked_at"].as_str() {
                Some(time) => {
                    self.updated.set_tooltip_text(Some(&format!(
                        "Last successful check: {time} · Ctrl+R to refresh"
                    )));
                    let local = glib::DateTime::from_iso8601(time, None)
                        .and_then(|t| t.to_local())
                        .and_then(|t| t.format("%H:%M:%S"));
                    format!("Updated {}", local.as_deref().unwrap_or(time))
                }
                None if self.demo => "Preview · Ctrl+R to refresh".into(),
                None => "Ctrl+R to refresh".into(),
            });
            self.diagnostic_history.take();
            self.data.replace(d);
        }
    }
    pub fn copy_report(self: &Rc<Self>) {
        let (d, stale) = match self.diagnostic_history.borrow().as_ref() {
            Some(previous) => (previous.clone(), true),
            None => (self.data.borrow().clone(), false),
        };
        if d.is_null() {
            self.notice("Refresh connections to create a diagnostic report");
            return;
        }
        self.worker(
            move |s, _| {
                let report = s.diagnostics(&d);
                if !stale {
                    return Ok(report);
                }
                // Helper and session fields are checked at copy time; only network data is historical.
                let mut redacted: Value =
                    serde_json::from_str(&report).map_err(|e| e.to_string())?;
                redacted["network_observation_status"] = "stale".into();
                serde_json::to_string_pretty(&redacted).map_err(|e| e.to_string())
            },
            move |u, r| match r {
                Ok(report) => {
                    u.win.clipboard().set_text(&report);
                    u.notice(if stale {
                        "Redacted report copied with the last successful network observation"
                    } else {
                        "Diagnostic report copied · names and addresses removed"
                    });
                }
                Err(e) => u.error(&e),
            },
        );
    }
}
pub fn demo_helper() -> Value {
    json!({"current":false,"installed":false,"authorization_available":true,"reason":""})
}
