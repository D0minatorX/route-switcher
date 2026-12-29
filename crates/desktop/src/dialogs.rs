use crate::ui::{Ui, button, demo_helper, icon_button, label, margin, rows, text};
use adw::prelude::*;
use gtk::{Orientation::Vertical, gio, glib};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const ROUTES: [&str; 5] = ["system", "wifi", "ethernet", "vpn", "direct"];
fn route_index(mode: &str) -> u32 {
    ROUTES.iter().position(|v| *v == mode).unwrap_or(0) as u32
}
fn sheet(title: &str, width: i32, height: i32) -> (adw::Dialog, gtk::Box) {
    let d = adw::Dialog::builder()
        .title(title)
        .content_width(width)
        .content_height(height)
        .build();
    let t = adw::ToolbarView::new();
    t.add_top_bar(&adw::HeaderBar::new());
    d.set_child(Some(&t));
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    t.set_content(Some(&scroll));
    let b = gtk::Box::new(Vertical, 12);
    margin(&b, 20);
    scroll.set_child(Some(&b));
    (d, b)
}
fn action_row(name: &str, subtitle: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .use_markup(false)
        .title(name)
        .subtitle(subtitle)
        .subtitle_lines(3)
        .build()
}
fn closer(d: &adw::Dialog) -> impl FnOnce(&Rc<Ui>) + use<> {
    let weak = d.downgrade();
    move |u| {
        if let Some(d) = weak.upgrade() {
            d.close();
        }
        u.refresh();
    }
}
fn reload_profiles(d: &adw::Dialog) -> impl FnOnce(&Rc<Ui>) + use<> {
    let weak = d.downgrade();
    move |u| {
        if let Some(d) = weak.upgrade() {
            d.close();
            u.profiles();
        } else {
            u.refresh();
        }
    }
}
impl Ui {
    pub fn firewall(self: &Rc<Self>) {
        let u = self;
        let (d, b) = sheet("Firewall · UFW", 680, 650);
        u.guard(&b);
        b.append(&label("Firewall · UFW", "title-2"));
        b.append(&label("Manage incoming traffic from one IPv4 or IPv6 address. UFW must already be enabled. Existing rule order and other firewall policies still apply. Removal targets the matching UFW rule; review existing rules before removing.", "dim-label"));
        let address = gtk::Entry::builder()
            .placeholder_text("IP address, e.g. 192.168.1.20")
            .build();
        b.append(&address);
        for (title, action) in [("Allow incoming", "allow"), ("Block incoming", "deny")] {
            let control = button(title);
            let weak = Rc::downgrade(u);
            let address = address.clone();
            control.connect_clicked(move |_| {
                if let Some(u) = weak.upgrade() {
                    let ip = address.text().to_string();
                    u.change(
                        "Waiting for firewall authorization…",
                        move |_| crate::firewall::apply(&ip, action),
                        |_| {},
                    );
                }
            });
            b.append(&control);
        }

        let refresh = button("Load / refresh current rules…");
        b.append(&refresh);
        let list = gtk::Box::new(Vertical, 8);
        b.append(&list);
        let weak = Rc::downgrade(u);
        refresh.connect_clicked(move |_| {
            let Some(u) = weak.upgrade() else {
                return;
            };
            if u.preview() {
                return;
            }
            let list = list.clone();
            u.worker(
                |_, _| crate::firewall::listing(),
                move |u, result| {
                    while let Some(child) = list.first_child() {
                        list.remove(&child);
                    }
                    match result {
                        Err(e) => u.error(&e),
                        Ok(snapshot) => {
                            list.append(&label(&snapshot, "dim-label"));
                            for line in snapshot.lines() {
                                let Some((rule_ip, rule_action)) = crate::firewall::rule_spec(line)
                                else {
                                    continue;
                                };
                                let remove = button(&format!("Remove {line}"));
                                let weak = Rc::downgrade(u);
                                let rule = line.to_owned();
                                remove.connect_clicked(move |_| {
                                    let Some(u) = weak.upgrade() else {
                                        return;
                                    };
                                    let confirm = adw::AlertDialog::builder()
                                        .heading("Remove firewall rule?")
                                        .body(&rule)
                                        .build();
                                    confirm.add_responses(&[
                                        ("cancel", "Cancel"),
                                        ("remove", "Remove"),
                                    ]);
                                    confirm.set_response_appearance(
                                        "remove",
                                        adw::ResponseAppearance::Destructive,
                                    );
                                    let weak = Rc::downgrade(&u);
                                    confirm.connect_response(Some("remove"), move |_, _| {
                                        if let Some(u) = weak.upgrade() {
                                            u.change(
                                                "Removing firewall rule…",
                                                move |_| {
                                                    crate::firewall::remove(rule_ip, rule_action)
                                                },
                                                |_| {},
                                            );
                                        }
                                    });
                                    confirm.present(Some(&u.win));
                                });
                                list.append(&remove);
                            }
                        }
                    }
                },
            );
        });
        d.present(Some(&u.win));
    }
    pub fn about(self: &Rc<Self>) {
        adw::AboutDialog::builder()
            .application_name("Route Switcher")
            .application_icon("local.routeswitcher.App")
            .version(env!("CARGO_PKG_VERSION"))
            .comments("Internet preferences, local connections and VPN-aware app routing.")
            .build()
            .present(Some(&self.win));
    }
    pub fn setup(self: &Rc<Self>) {
        self.worker(
            |s, demo| {
                Ok(if demo {
                    demo_helper()
                } else {
                    s.helper_status()
                })
            },
            Self::present_setup,
        );
    }
    fn present_setup(u: &Rc<Self>, res: Result<Value, String>) {
        let h = match res {
            Ok(v) => v,
            Err(e) => return u.error(&e),
        };
        let (d, b) = sheet("Settings", 590, 620);
        u.guard(&b);
        Self::update_settings(u, &b);
        b.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        b.append(&label("Per-app routing helper", "title-2"));
        b.append(&label(
            if h["current"] == true {
                "Ready and up to date"
            } else if h["installed"] == true {
                "Update available"
            } else {
                "Not installed"
            },
            "heading",
        ));
        b.append(&label("The helper creates temporary network routes and launches apps as your user. Installing the helper and its authorization policy requires administrator authentication.","dim-label"));
        let reason = text(&h, "reason");
        if !reason.is_empty() {
            let message = if reason.contains("restricted") {
                format!("NoNewPrivs is enabled. {reason}")
            } else {
                reason.into()
            };
            b.append(&label(&message, "warning"));
        }
        let install = button(if h["installed"] == true {
            "Update helper"
        } else {
            "Install helper"
        });
        install.add_css_class("suggested-action");
        install.set_sensitive(h["current"] != true && h["authorization_available"] == true);
        let weak = Rc::downgrade(u);
        let dialog = d.downgrade();
        install.connect_clicked(move |_| {
            if let (Some(u), Some(d)) = (weak.upgrade(), dialog.upgrade()) {
                u.change(
                    "Waiting for administrator authorization…",
                    |s| s.install_helper(),
                    closer(&d),
                );
            }
        });
        b.append(&install);
        b.append(&label("For a system-wide installation, follow the included installation instructions. To install just the helper, use this button or copy the command into a normal terminal.","dim-label"));
        let copy = button("Copy helper installation command");
        let weak = Rc::downgrade(u);
        copy.connect_clicked(move |_| {
            if let Some(u) = weak.upgrade() {
                match helper_command() {
                    Ok(cmd) => {
                        u.win.clipboard().set_text(&cmd);
                        u.notice("Helper installation command copied");
                    }
                    Err(e) => u.error(&e),
                }
            }
        });
        b.append(&copy);
        d.present(Some(&u.win));
    }
    fn update_settings(u: &Rc<Self>, b: &gtk::Box) {
        b.append(&label("Software updates", "title-2"));
        b.append(&label(
            &format!("Route Switcher {}", env!("CARGO_PKG_VERSION")),
            "heading",
        ));
        let source = gtk::LinkButton::with_label(
            crate::updates::REPOSITORY,
            "D0minatorX / route-switcher · GitHub releases",
        );
        source.set_halign(gtk::Align::Start);
        b.append(&source);
        let status = label(
            "Updates use the latest stable release. Your profiles and connection settings are kept.",
            "dim-label",
        );
        b.append(&status);
        let check = button("Check for updates");
        let update = button("Update");
        update.add_css_class("suggested-action");
        update.set_visible(false);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        actions.append(&check);
        actions.append(&update);
        b.append(&actions);
        let available = Rc::new(RefCell::new(None::<crate::updates::Release>));
        let weak = Rc::downgrade(u);
        let output = status.downgrade();
        let action = update.downgrade();
        let selected = available.clone();
        check.connect_clicked(move |_| {
            let Some(u) = weak.upgrade() else {
                return;
            };
            if u.preview() {
                return;
            }
            if let Some(output) = output.upgrade() {
                output.set_text("Checking GitHub releases…");
            }
            let output = output.clone();
            let action = action.clone();
            let selected = selected.clone();
            u.worker(
                |_, _| crate::updates::check(),
                move |_, result| {
                    let (Some(output), Some(action)) = (output.upgrade(), action.upgrade()) else {
                        return;
                    };
                    match result {
                        Ok(Some(release)) => {
                            output.set_text(&format!("Version {} is available.", release.version));
                            action.set_label(&format!("Update to {}", release.version));
                            action.set_visible(true);
                            *selected.borrow_mut() = Some(release);
                        }
                        Ok(None) => {
                            output.set_text("You are running the latest stable version.");
                            action.set_visible(false);
                            *selected.borrow_mut() = None;
                        }
                        Err(e) => {
                            output.set_text(&e);
                            action.set_visible(false);
                            *selected.borrow_mut() = None;
                        }
                    }
                },
            );
        });
        let weak = Rc::downgrade(u);
        let output = status.downgrade();
        let action = update.downgrade();
        let checker = check.downgrade();
        update.connect_clicked(move |_| {
            let Some(u) = weak.upgrade() else { return; };
            if u.preview() { return; }
            let Some(release) = available.borrow().clone() else { return; };
            if let Some(output) = output.upgrade() { output.set_text("Downloading and verifying the update…"); }
            let output = output.clone(); let action = action.clone(); let checker = checker.clone();
            u.mutation(move |_| crate::updates::install(&release), move |_, result| {
                let Some(output) = output.upgrade() else { return; };
                match result {
                    Ok(target) => {
                        output.set_text("Update installed. Restarting Route Switcher…");
                        if let Some(action) = action.upgrade() { action.set_visible(false); }
                        if let Some(checker) = checker.upgrade() { checker.set_sensitive(false); }
                        // Replace this process so the old D-Bus owner cannot capture the launch.
                        use std::os::unix::process::CommandExt;
                        let error = std::process::Command::new(target).exec();
                        output.set_text(&format!("Update installed, but automatic restart failed: {error}. Quit and reopen Route Switcher."));
                    }
                    Err(e) => output.set_text(&e),
                }
            });
        });
    }
    pub fn profiles(self: &Rc<Self>) {
        self.worker(
            |s, demo| Ok((s.profiles()?, if demo { None } else { s.active_profile() })),
            Self::present_profiles,
        );
    }
    fn present_profiles(u: &Rc<Self>, res: Result<(Value, Option<String>), String>) {
        let (p, active) = match res {
            Ok(v) => v,
            Err(e) => return u.error(&e),
        };
        if !u.demo {
            u.set_profile_name(active.as_deref());
        }
        let (d, b) = sheet("Connection profiles", 640, 590);
        u.guard(&b);
        b.append(&label("Your connection presets", "title-2"));
        b.append(&label("Apply a connection preference and saved app assignments. You can rename, edit or remove any profile.","dim-label"));
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");
        b.append(&list);
        for (name, def) in p.as_object().into_iter().flatten() {
            let row = action_row(name, text(def, "description"));
            let selected = active.as_deref() == Some(name);
            let apply = button(if selected { "Active" } else { "Apply" });
            if selected {
                apply.add_css_class("suggested-action");
            }
            let weak = d.downgrade();
            let n = name.clone();
            u.click(&apply, move |u| {
                if let Some(d) = weak.upgrade() {
                    let name = n.clone();
                    u.change(
                        "Applying profile…",
                        move |s| s.apply_profile(&name),
                        closer(&d),
                    );
                }
            });
            let edit = icon_button("document-edit-symbolic", "Edit profile");
            let n = name.clone();
            let def = def.clone();
            let weak = d.downgrade();
            u.click(&edit, move |u| {
                if let Some(d) = weak.upgrade() {
                    d.close();
                }
                u.editor(&n, &def);
            });
            let del = icon_button("user-trash-symbolic", "Delete profile");
            let weak = d.downgrade();
            let n = name.clone();
            u.click(&del, move |u| {
                if let Some(d) = weak.upgrade() {
                    u.confirm_delete(&d, &n)
                }
            });
            for w in [apply, edit, del] {
                w.set_valign(gtk::Align::Center);
                row.add_suffix(&w);
            }
            list.append(&row);
        }
        let name = gtk::Entry::builder()
            .placeholder_text("Name this setup")
            .max_length(48)
            .build();
        b.append(&name);
        let require =
            gtk::CheckButton::with_label("Require an active IPv4 VPN route when applying");
        b.append(&require);
        let save = button("Save current setup");
        save.add_css_class("suggested-action");
        let weak = d.downgrade();
        u.click(&save, move |u| {
            if let Some(d) = weak.upgrade() {
                let n = name.text().to_string();
                let vpn = require.is_active();
                u.change(
                    "Saving current setup…",
                    move |s| {
                        s.save_profile(&n, vpn)?;
                        Ok("Current setup saved".into())
                    },
                    reload_profiles(&d),
                );
            }
        });
        b.append(&save);
        d.present(Some(&u.win));
    }
    pub fn confirm_delete(self: &Rc<Self>, parent: &adw::Dialog, name: &str) {
        let confirm=adw::AlertDialog::builder().heading(format!("Delete “{name}”?")).body("This removes the saved profile. Current connection settings and app assignments stay in place.").build();
        confirm.add_response("cancel", "Cancel");
        confirm.add_response("delete", "Delete");
        confirm.set_default_response(Some("cancel"));
        confirm.set_close_response("cancel");
        confirm.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        let weak = Rc::downgrade(self);
        let parent = parent.downgrade();
        let n = name.to_owned();
        confirm.connect_response(Some("delete"), move |_, _| {
            if let (Some(u), Some(p)) = (weak.upgrade(), parent.upgrade()) {
                let n = n.clone();
                u.change(
                    "Removing profile…",
                    move |s| {
                        s.delete_profile(&n)?;
                        Ok("Profile removed".into())
                    },
                    reload_profiles(&p),
                );
            }
        });
        confirm.present(Some(&self.win));
    }
    pub fn editor(self: &Rc<Self>, original: &str, def: &Value) {
        let (d, b) = sheet("Edit profile", 585, 525);
        self.guard(&b);
        b.append(&label("Profile name", "heading"));
        let name = gtk::Entry::builder().text(original).max_length(48).build();
        b.append(&name);
        b.append(&label("Preferred internet connection", "heading"));
        let mode = gtk::DropDown::from_strings(&["System priorities", "Wi-Fi", "Ethernet"]);
        mode.set_selected(route_index(text(def, "mode")));
        b.append(&mode);
        let vpn = gtk::CheckButton::with_label("Require an active IPv4 VPN route when applying");
        vpn.set_active(def["require_vpn"] == true);
        b.append(&vpn);
        let keep = gtk::CheckButton::with_label("Keep current app assignments when applying");
        keep.set_active(def["keep_apps"] == true);
        b.append(&keep);
        let draft = Rc::new(RefCell::new(def["apps"].clone()));
        let count = label(&assignment_count(&draft.borrow()), "dim-label");
        b.append(&count);
        let capture = button("Replace saved assignments with current setup");
        let captured = draft.clone();
        let keep_weak = keep.downgrade();
        let count = count.downgrade();
        let wd = d.downgrade();
        self.click(&capture, move |u| {
            let draft = captured.clone();
            let count = count.clone();
            let keep = keep_weak.clone();
            let wd = wd.clone();
            u.worker(
                |s, demo| {
                    if demo {
                        Ok(json!({"sample.browser.desktop":"wifi"}))
                    } else {
                        s.try_app_rules()
                    }
                },
                move |u, r| {
                    if wd.upgrade().is_none_or(|d| !d.is_mapped()) {
                        return;
                    }
                    match r {
                        Ok(apps) => {
                            if let (Some(c), Some(k)) = (count.upgrade(), keep.upgrade()) {
                                c.set_text(&assignment_count(&apps));
                                k.set_active(false);
                                *draft.borrow_mut() = apps;
                            }
                        }
                        Err(e) => u.error(&e),
                    }
                },
            );
        });
        b.append(&capture);
        b.append(&label(
            "Apply the profile to use its updated settings.",
            "dim-label",
        ));
        let save = button("Save changes");
        save.add_css_class("suggested-action");
        let orig = original.to_owned();
        let weak = d.downgrade();
        self.click(&save, move |u| {
            if let Some(d) = weak.upgrade() {
                let name = name.text().to_string();
                if name.trim().is_empty() {
                    u.error("Enter a profile name.");
                    return;
                }
                let mode = ROUTES[mode.selected() as usize];
                let require = vpn.is_active();
                let keep = keep.is_active();
                let apps = draft.borrow().clone();
                let old = orig.clone();
                u.change(
                    "Saving profile edits…",
                    move |s| {
                        s.update_profile(&old, &name, mode, apps, require, keep)?;
                        Ok("Profile updated".into())
                    },
                    reload_profiles(&d),
                );
            }
        });
        b.append(&save);
        d.present(Some(&self.win));
    }
    pub fn decky(self: &Rc<Self>) {
        use route_switcher_core::decky;
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let exe = std::env::current_exe().unwrap_or_default();
        let st = decky::status(
            &home,
            "/home/deck/homebrew".as_ref(),
            &decky::source_candidates(&exe),
        );
        let (d, b) = sheet("Decky plugin", 560, 360);
        self.guard(&b);
        b.append(&label("Decky plugin", "title-2"));
        let update_text = match st.update() {
            decky::UpdateState::Version { installed, bundled } => format!(
                "Update available (installed {installed} \u{2192} bundled {bundled}). Administrator authorization is required and Decky Loader restarts."
            ),
            _ => "Plugin files differ from this app. Update to sync them. Administrator authorization is required and Decky Loader restarts.".to_string(),
        };
        let (text, action) = match (&st.homebrew, &st.source) {
            (None, _) => (
                "Decky Loader was not found on this computer. Install it from https://decky.xyz, then reopen this window. The plugin also works on its own without this app.",
                None,
            ),
            (_, None) => (
                "The bundled plugin files were not found next to this app. Reinstall Route Switcher from the full release bundle.",
                None,
            ),
            (_, _) if st.installed && st.update() != decky::UpdateState::UpToDate => {
                (update_text.as_str(), Some("Update plugin"))
            }
            (_, _) if st.installed => (
                "The Route Switcher plugin is installed in Decky Loader. Reinstall to update it, or remove it. Administrator authorization is required and Decky Loader restarts.",
                Some("Reinstall"),
            ),
            _ => (
                "Decky Loader detected. Install the Route Switcher plugin for Game Mode. Administrator authorization is required and Decky Loader restarts.",
                Some("Install plugin"),
            ),
        };
        let note = label(text, "dim-label");
        note.set_wrap(true);
        b.append(&note);
        let mut buttons = Vec::new();
        if let Some(title) = action {
            buttons.push((title, true));
        }
        if st.installed {
            buttons.push(("Uninstall plugin", false));
        }
        let st = std::sync::Arc::new(st);
        for (title, install) in buttons {
            let c = button(title);
            let weak = Rc::downgrade(self);
            let (st, d) = (st.clone(), d.clone());
            c.connect_clicked(move |_| {
                if let Some(u) = weak.upgrade() {
                    d.close();
                    let st = st.clone();
                    u.change(
                        "Waiting for administrator authorization…",
                        move |_| {
                            if install {
                                decky::install(&st)
                            } else {
                                decky::uninstall(&st)
                            }
                        },
                        |_| {},
                    );
                }
            });
            b.append(&c);
        }
        d.present(Some(&self.win));
    }
    pub fn split(self: &Rc<Self>) {
        self.worker(
            |s, demo| {
                if demo {
                    return Ok((
                        sample_apps(),
                        json!({"mode":"exclude","apps":{},"cidrs":[]}),
                        demo_helper(),
                    ));
                }
                Ok((installed_apps(), s.split_config()?, s.helper_status()))
            },
            Self::present_split,
        );
    }
    fn present_split(u: &Rc<Self>, res: Result<(Vec<DesktopEntry>, Value, Value), String>) {
        let (apps, config, helper) = match res {
            Ok(v) => v,
            Err(e) => return u.error(&e),
        };
        let (d, b) = sheet("Split tunnel", 700, 680);
        u.guard(&b);
        b.append(&label("Split tunnel", "title-2"));
        b.append(&label("Choose which apps go through the VPN and which bypass it. Apps are routed when launched from Route Switcher. Destinations apply to the whole computer and need administrator authorization. IPv4 only.", "dim-label"));
        let data = u.data.borrow();
        let vpn = data["effective"]["vpn"] == true || rows(&data, "tunnels").next().is_some();
        drop(data);
        if !vpn {
            b.append(&label(
                "No VPN detected. Connect a VPN before using VPN-only modes.",
                "error",
            ));
        }
        if helper["current"] != true {
            b.append(&label("The per-app system helper is not installed or is outdated. Set it up from Per-app routing first.", "error"));
        }
        let mode = gtk::DropDown::from_strings(&[
            "Off",
            "Only selected via VPN",
            "All via VPN except selected",
        ]);
        mode.set_selected(match text(&config, "mode") {
            "include" => 1,
            "exclude" => 2,
            _ => 0,
        });
        b.append(&mode);
        b.append(&label("Apps", "heading"));
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(220)
            .child(&list)
            .build();
        b.append(&scroll);
        let switches: Rc<RefCell<Vec<(String, gtk::Switch)>>> = Rc::default();
        for app in apps {
            let row = action_row(&app.name, "");
            let sw = gtk::Switch::builder().valign(gtk::Align::Center).build();
            sw.set_active(config["apps"].get(&app.id).is_some());
            row.add_suffix(&sw);
            list.append(&row);
            switches.borrow_mut().push((app.id, sw));
        }
        b.append(&label(
            "Destinations (one IPv4 address or CIDR per line)",
            "heading",
        ));
        let view = gtk::TextView::builder()
            .monospace(true)
            .wrap_mode(gtk::WrapMode::None)
            .height_request(90)
            .build();
        let current = config["cidrs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        view.buffer().set_text(&current);
        b.append(&view);
        let save = button("Save and apply");
        save.add_css_class("suggested-action");
        b.append(&save);
        let weak = d.downgrade();
        u.click(&save, move |u| {
            let Some(d) = weak.upgrade() else { return };
            let mode = ["off", "include", "exclude"][mode.selected().min(2) as usize];
            let apps = switches
                .borrow()
                .iter()
                .filter(|(_, sw)| sw.is_active())
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            let buf = view.buffer();
            let cidrs = buf
                .text(&buf.start_iter(), &buf.end_iter(), false)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            u.change(
                "Saving split tunnel…",
                move |s| {
                    s.save_split(mode, &apps, &cidrs)?;
                    s.split_apply()
                },
                closer(&d),
            );
        });
        d.present(Some(&u.win));
    }
    pub fn apps(self: &Rc<Self>) {
        self.worker(
            |s, demo| {
                if demo {
                    return Ok((
                        sample_apps(),
                        json!({"sample.browser.desktop":"wifi"}),
                        json!([]),
                        demo_helper(),
                    ));
                }
                let rules = s.try_app_rules()?;
                Ok((installed_apps(), rules, s.sessions(), s.helper_status()))
            },
            Self::present_apps,
        );
    }
    fn present_apps(u: &Rc<Self>, res: Result<(Vec<DesktopEntry>, Value, Value, Value), String>) {
        let (apps, rules, sessions, helper) = match res {
            Ok(v) => v,
            Err(e) => return u.error(&e),
        };
        let d = adw::Dialog::builder()
            .title("Per-app routing")
            .content_width(735)
            .content_height(620)
            .build();
        d.add_css_class("per-app-popup");
        let toolbar = adw::ToolbarView::new();
        toolbar.add_css_class("app-routes-surface");
        toolbar.add_top_bar(&adw::HeaderBar::new());
        d.set_child(Some(&toolbar));
        let b = gtk::Box::new(Vertical, 10);
        margin(&b, 18);
        toolbar.set_content(Some(&b));
        u.guard(&b);
        b.append(&label("Choose a connection for each app", "title-2"));
        if u.data.borrow()["mix"] == true {
            b.append(&label(
                "Launching is off while Wi-Fi and Ethernet are combined. Stop combining first.",
                "warning",
            ));
        }
        b.append(&label("Save a connection and launch the app here. Close existing instances first. Apps started elsewhere keep their existing route.","dim-label"));
        b.append(&label("Routed launches require administrator authorization. With a full-tunnel VPN, internet stays inside the VPN and the selected adapter handles local IPv4 traffic. Apps stop if the VPN changes. Your VPN must allow forwarded LAN traffic. LAN discovery, hosting, Flatpak and apps that hand off to another process may require a normal launch.","dim-label"));
        if helper["current"] != true {
            let setup = button("Set up per-app system helper…");
            setup.add_css_class("app-helper-install");
            let wd = d.downgrade();
            u.click(&setup, move |u| {
                if let Some(d) = wd.upgrade() {
                    d.close();
                }
                u.setup();
            });
            b.append(&setup);
        }
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search installed applications")
            .build();
        search.add_css_class("app-routes-search");
        b.append(&search);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");
        list.add_css_class("app-routes-list");
        list.set_placeholder(Some(&label("No matching applications", "dim-label")));
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        b.append(&scroll);
        for app in apps {
            u.app_row(&list, &d, app, &rules, &sessions);
        }
        let weak = search.downgrade();
        list.set_filter_func(move |r| {
            let query = weak
                .upgrade()
                .map(|s| s.text().to_lowercase())
                .unwrap_or_default();
            r.downcast_ref::<adw::ActionRow>()
                .is_some_and(|r| r.title().to_lowercase().contains(&query))
        });
        let weak = list.downgrade();
        search.connect_search_changed(move |_| {
            if let Some(l) = weak.upgrade() {
                l.invalidate_filter()
            }
        });
        d.present(Some(&u.win));
    }
    fn app_row(
        self: &Rc<Self>,
        list: &gtk::ListBox,
        dialog: &adw::Dialog,
        app: DesktopEntry,
        rules: &Value,
        sessions: &Value,
    ) {
        let active: Vec<_> = sessions
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["app_id"] == app.id)
            .map(|v| {
                format!(
                    "{} · {}",
                    text(v, "device"),
                    match v["vpn"].as_bool() {
                        Some(true) => "VPN verified",
                        Some(false) => "Direct route verified",
                        None => "VPN unverified",
                    }
                )
            })
            .collect();
        let subtitle = if active.is_empty() {
            "No active routed launch".into()
        } else {
            active.join("\n")
        };
        let row = action_row(&app.name, &subtitle);
        if let Some(icon) = app
            .icon
            .as_ref()
            .and_then(|v| gio::Icon::for_string(v).ok())
        {
            row.add_prefix(&gtk::Image::from_gicon(&icon));
        }
        let route =
            gtk::DropDown::from_strings(&["System", "Wi-Fi", "Ethernet", "VPN", "Bypass VPN"]);
        route.set_valign(gtk::Align::Center);
        let saved = Rc::new(Cell::new(route_index(text(rules, &app.id))));
        route.set_selected(saved.get());
        route.set_tooltip_text(Some("Connection when launched here"));
        row.add_suffix(&route);
        let weak = Rc::downgrade(self);
        let id = app.id.clone();
        let skip = Rc::new(Cell::new(false));
        route.connect_selected_notify(move |dropdown| {
            let Some(u) = weak.upgrade() else { return };
            let idx = dropdown.selected();
            if skip.get() || idx == saved.get() {
                return;
            }
            if u.demo {
                u.notice("Preview selection · assignment will not be saved");
                return;
            }
            let saved = saved.clone();
            let skip = skip.clone();
            let weak = dropdown.downgrade();
            let id = id.clone();
            u.mutation(
                move |s| {
                    s.save_app_rule(&id, ROUTES[idx as usize])?;
                    Ok(s.active_profile())
                },
                move |u, r| match r {
                    Ok(active) => {
                        saved.set(idx);
                        u.set_profile_name(active.as_deref());
                    }
                    Err(e) => {
                        if let Some(d) = weak.upgrade() {
                            skip.set(true);
                            d.set_selected(saved.get());
                            skip.set(false);
                        }
                        u.error(&e);
                    }
                },
            );
        });
        let launch = icon_button(
            "media-playback-start-symbolic",
            "Launch app with this connection",
        );
        launch.add_css_class("app-route-launch");
        launch.set_valign(gtk::Align::Center);
        let weak = dialog.downgrade();
        // An insensitive button must stay unguarded, or finishing a task would enable it.
        let combined = self.data.borrow()["mix"] == true;
        launch.set_sensitive(!combined);
        let launch_guard = (!combined).then_some(&launch);
        connect_launch(self, launch_guard, move |u| {
            if let Some(d) = weak.upgrade() {
                let mode = ROUTES[route.selected() as usize];
                let app = app.clone();
                u.change(
                    "Launching application…",
                    move |s| {
                        if mode == "system" {
                            let entry = gio_unix::DesktopAppInfo::new(&app.id)
                                .ok_or("Application is no longer installed.")?;
                            entry
                                .launch(&[], None::<&gio::AppLaunchContext>)
                                .map_err(|e| e.to_string())?;
                            return Ok(format!("Launched {}", app.name));
                        }
                        let argv =
                            route_switcher_core::desktop_command(&app.exec, &app.name, &app.file)?;
                        s.launch_app(&app.id, argv, mode)
                    },
                    closer(&d),
                );
            }
        });
        row.add_suffix(&launch);
        list.append(&row);
    }
    pub fn combine(self: &Rc<Self>) {
        let data = self.data.borrow();
        let active = data["mix"] == true;
        let dropped: Vec<_> = rows(&data, "dropped").filter_map(Value::as_str).collect();
        let mut body = String::from(
            "New connections are shared between both links, so multi-connection downloads and several apps add up. A single download stream or game connection uses only one link. Some sites may ask you to sign in again because you appear from two addresses. Tethered phones may use mobile data. Stop combining before launching an app on a chosen connection.",
        );
        if active && !dropped.is_empty() {
            body.push_str(&format!(
                "\n\nCurrently skipped: {}. It is added back when it responds again.",
                dropped.join(", ")
            ));
        }
        let d = adw::AlertDialog::builder()
            .heading("Combine Wi-Fi and Ethernet")
            .body(body)
            .build();
        let shares = ["Wi-Fi share", "Ethernet share"].map(|title| {
            let row = adw::SpinRow::with_range(1., 10., 1.);
            row.set_title(title);
            row
        });
        d.add_response("close", "Close");
        if active {
            d.add_response("stop", "Stop combining");
        } else {
            let list = gtk::ListBox::new();
            list.set_selection_mode(gtk::SelectionMode::None);
            list.add_css_class("boxed-list");
            for row in &shares {
                list.append(row);
            }
            d.set_extra_child(Some(&list));
            d.add_response("combine", "Combine");
            d.set_response_appearance("combine", adw::ResponseAppearance::Suggested);
        }
        d.set_close_response("close");
        let weak = Rc::downgrade(self);
        d.connect_response(None, move |_, response| {
            let Some(u) = weak.upgrade() else { return };
            match response {
                "stop" => u.change("Stopping…", |s| s.stop_balance(), Ui::refresh),
                "combine" if !u.preview() => {
                    let [wifi, ethernet] = [0, 1].map(|i| shares[i].value() as u8);
                    if u.helper.borrow()["current"] != true {
                        u.notice("Install or update the system helper, then combine again");
                        u.setup();
                        return;
                    }
                    u.change(
                        "Waiting for administrator authorization…",
                        move |s| s.apply_balance(wifi, ethernet),
                        Ui::refresh,
                    );
                }
                _ => {}
            }
        });
        d.present(Some(&self.win));
    }
}
fn connect_launch(ui: &Rc<Ui>, button: Option<&gtk::Button>, run: impl Fn(&Rc<Ui>) + 'static) {
    if let Some(button) = button {
        ui.click(button, run);
    }
}
fn assignment_count(v: &Value) -> String {
    format!(
        "Saved app assignments: {}",
        v.as_object().map_or(0, |m| m.len())
    )
}
fn helper_command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("Cannot locate release directory.")?;
    let installer = dir.join("route-switcher-install");
    let quote = |p: &std::path::Path| {
        glib::shell_quote(p)
            .into_string()
            .map_err(|_| "Installer path cannot be copied as text.".to_owned())
    };
    Ok(format!(
        "sudo {} --source {} --helper-only",
        quote(&installer)?,
        quote(dir)?
    ))
}
#[derive(Clone)]
struct DesktopEntry {
    id: String,
    name: String,
    icon: Option<String>,
    exec: String,
    file: String,
}
fn installed_apps() -> Vec<DesktopEntry> {
    let mut entries: Vec<_> = gio::AppInfo::all()
        .into_iter()
        .filter_map(|a| {
            let a = a.downcast::<gio_unix::DesktopAppInfo>().ok()?;
            if !a.should_show() || a.boolean("Terminal") {
                return None;
            }
            Some(DesktopEntry {
                id: a.id()?.to_string(),
                name: a.display_name().to_string(),
                icon: a.icon().and_then(|i| i.to_string()).map(|g| g.to_string()),
                exec: a.string("Exec")?.to_string(),
                file: a.filename()?.to_str()?.into(),
            })
        })
        .collect();
    entries.sort_by_cached_key(|a| a.name.to_lowercase());
    entries
}
fn sample_apps() -> Vec<DesktopEntry> {
    [
        ("browser", "Browser", "web-browser-symbolic"),
        ("chat", "Chat", "user-available-symbolic"),
        ("music", "Music", "audio-x-generic-symbolic"),
        ("game", "Game", "applications-games-symbolic"),
    ]
    .into_iter()
    .map(|(id, name, icon)| DesktopEntry {
        id: format!("sample.{id}.desktop"),
        name: name.into(),
        icon: Some(icon.into()),
        exec: "".into(),
        file: "sample.desktop".into(),
    })
    .collect()
}
