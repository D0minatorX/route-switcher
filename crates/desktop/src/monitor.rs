//! Rust-owned speed sampling and preferences; the GNOME extension only renders it.
use crate::{
    traffic::{self, Sampler},
    ui::Ui,
};
use adw::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};
const IFACE: &str = "local.routeswitcher.Speed";
const PATH: &str = "/local/routeswitcher/Speed";
const UUID: &str = "routeswitcher@local";
const XML: &str = r#"<node><interface name="local.routeswitcher.Speed">
<method name="Activate"/><method name="Quit"/><method name="AttachPanel"/><method name="DetachPanel"/>
<method name="SetDirection"><arg type="s" direction="in" name="direction"/></method>
<property name="Direction" type="s" access="read"/><property name="Label" type="s" access="read"/>
<property name="Available" type="b" access="read"/><property name="PanelConnected" type="b" access="read"/>
<property name="DownloadRate" type="d" access="read"/><property name="UploadRate" type="d" access="read"/>
</interface></node>"#;
fn load_direction(path: &Path) -> bool {
    let read = || -> Option<Vec<u8>> {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() >= 4096 {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(4096).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    };
    read()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .is_some_and(|v| v["direction"] == "upload")
}
fn save_direction(path: &Path, upload: bool) -> Result<(), String> {
    let parent = path.parent().ok_or("Missing settings directory")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut next = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    next.write_all(if upload {
        b"{\"direction\":\"upload\"}\n"
    } else {
        b"{\"direction\":\"download\"}\n"
    })
    .map_err(|e| e.to_string())?;
    next.as_file().sync_all().map_err(|e| e.to_string())?;
    next.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub struct Monitor {
    ui: Weak<Ui>,
    app: adw::Application,
    connection: gio::DBusConnection,
    registration: RefCell<Option<gio::RegistrationId>>,
    watch: RefCell<Option<gio::WatcherId>>,
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
    owner: RefCell<Option<String>>,
    upload: Cell<bool>,
    rate: Cell<Option<(f64, f64)>>,
    config: PathBuf,
}
impl Monitor {
    pub fn start(ui: &Rc<Ui>, app: &adw::Application) -> Result<Rc<Self>, String> {
        let connection = app.dbus_connection().ok_or("Session bus unavailable")?;
        let config = ui.service.paths.config.join("indicator.json");
        let upload = load_direction(&config);
        ui.direction.set_selected(u32::from(upload));
        let monitor = Rc::new(Self {
            ui: Rc::downgrade(ui),
            app: app.clone(),
            connection,
            registration: RefCell::default(),
            watch: RefCell::default(),
            hold: RefCell::default(),
            owner: RefCell::default(),
            upload: Cell::new(upload),
            rate: Cell::new(None),
            config,
        });
        let info = gio::DBusNodeInfo::for_xml(XML)
            .map_err(|e| e.to_string())?
            .lookup_interface(IFACE)
            .ok_or("Missing speed interface")?;
        let weak = Rc::downgrade(&monitor);
        let property_weak = weak.clone();
        let id = monitor
            .connection
            .register_object(PATH, &info)
            .method_call(move |_, sender, _, _, method, args, invocation| {
                let Some(m) = weak.upgrade() else {
                    invocation.return_dbus_error("local.routeswitcher.Error", "Monitor closed");
                    return;
                };
                let error = match method {
                    "Activate" => {
                        m.app.activate();
                        None
                    }
                    "Quit" => {
                        if m.ui.upgrade().is_some_and(|u| u.busy.get()) {
                            Some("Wait for the current operation to finish".into())
                        } else {
                            m.app.quit();
                            None
                        }
                    }
                    "AttachPanel" => {
                        if let Some(sender) = sender {
                            m.attach(sender);
                        }
                        None
                    }
                    "DetachPanel" => {
                        if m.owner.borrow().as_deref() == sender {
                            m.detach();
                        }
                        None
                    }
                    "SetDirection" => match args.get::<(String,)>() {
                        Some((value,)) if value == "download" || value == "upload" => {
                            m.set_direction(value == "upload").err()
                        }
                        _ => Some("Expected download or upload".into()),
                    },
                    _ => Some("Unknown speed monitor method".into()),
                };
                if let Some(e) = error {
                    invocation.return_dbus_error("local.routeswitcher.Error", &e);
                } else {
                    invocation.return_value(Some(&().to_variant()));
                }
            })
            .property(move |_, _, _, _, property| {
                property_weak
                    .upgrade()
                    .map(|m| m.property(property))
                    .unwrap_or_else(|| "".to_variant())
            })
            .build()
            .map_err(|e| e.to_string())?;
        monitor.registration.replace(Some(id));
        let weak = Rc::downgrade(&monitor);
        ui.direction.connect_selected_notify(move |d| {
            if let Some(m) = weak.upgrade()
                && let Err(e) = m.set_direction(d.selected() == 1)
            {
                d.set_selected(u32::from(m.upload.get()));
                if let Some(u) = m.ui.upgrade() {
                    u.notice(&format!("Could not save speed preference: {e}"));
                }
            }
        });
        let weak = Rc::downgrade(&monitor);
        ui.win.connect_close_request(move |win| {
            if let Some(m) = weak.upgrade()
                && m.hold.borrow().is_some()
            {
                win.set_visible(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&monitor);
        glib::spawn_future_local(async move {
            let start = Instant::now();
            let mut sampler = Sampler::default();
            loop {
                // sysfs I/O and sampling run outside GTK's main thread; never overlap samples.
                let result =
                    gio::spawn_blocking(|| traffic::read(Path::new("/sys/class/net"))).await;
                let Some(m) = weak.upgrade() else {
                    break;
                };
                let rate = match result {
                    Ok(c) => sampler.sample(start.elapsed().as_secs_f64(), c),
                    Err(_) => None,
                };
                m.rate.set(rate);
                m.publish();
                drop(m);
                glib::timeout_future(Duration::from_secs(1)).await;
            }
        });
        monitor.publish();
        Ok(monitor)
    }
    fn set_direction(&self, upload: bool) -> Result<(), String> {
        if upload != self.upload.get() {
            save_direction(&self.config, upload)?;
            self.upload.set(upload);
            self.publish();
        }
        Ok(())
    }
    fn label(&self) -> String {
        traffic::format_rate(
            self.rate
                .get()
                .map(|(rx, tx)| if self.upload.get() { tx } else { rx }),
        )
    }
    fn property(&self, name: &str) -> glib::Variant {
        match name {
            "Direction" => if self.upload.get() {
                "upload"
            } else {
                "download"
            }
            .to_variant(),
            "Label" => self.label().to_variant(),
            "Available" => self.rate.get().is_some().to_variant(),
            "PanelConnected" => self.hold.borrow().is_some().to_variant(),
            "DownloadRate" => self.rate.get().map_or(0., |r| r.0).to_variant(),
            "UploadRate" => self.rate.get().map_or(0., |r| r.1).to_variant(),
            _ => "".to_variant(),
        }
    }
    fn publish(&self) {
        let props: BTreeMap<_, _> = [
            "Direction",
            "Label",
            "Available",
            "PanelConnected",
            "DownloadRate",
            "UploadRate",
        ]
        .into_iter()
        .map(|n| (n, self.property(n)))
        .collect();
        let _ = self.connection.emit_signal(
            None,
            PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            Some(&(IFACE, props, Vec::<String>::new()).to_variant()),
        );
        if let Some(u) = self.ui.upgrade() {
            u.speed.set_text(&format!(
                "{} {}",
                if self.upload.get() { "↑" } else { "↓" },
                self.label()
            ));
            u.direction.set_selected(u32::from(self.upload.get()));
            u.panel_status.set_text(if self.hold.borrow().is_some() {
                "Connected to GNOME top bar. Closing the window keeps the monitor running."
            } else {
                "GNOME indicator not connected. Install it below, then enable it in Extensions."
            });
        }
    }
    fn attach(self: &Rc<Self>, sender: &str) {
        if self.owner.borrow().as_deref() == Some(sender) {
            return;
        }
        if let Some(w) = self.watch.take() {
            gio::bus_unwatch_name(w);
        }
        self.owner.replace(Some(sender.into()));
        self.hold.replace(Some(self.app.hold()));
        let weak = Rc::downgrade(self);
        let w = gio::bus_watch_name_on_connection(
            &self.connection,
            sender,
            gio::BusNameWatcherFlags::NONE,
            |_, _, _| {},
            move |_, _| {
                if let Some(m) = weak.upgrade() {
                    m.detach();
                }
            },
        );
        self.watch.replace(Some(w));
        self.publish();
    }
    fn detach(&self) {
        self.owner.take();
        if let Some(w) = self.watch.take() {
            gio::bus_unwatch_name(w);
        }
        // GNOME also detaches the panel during locking and extension reloads.
        // Preserve window visibility; only explicit activation should open it.
        self.hold.take();
        self.publish();
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(w) = self.watch.take() {
            gio::bus_unwatch_name(w);
        }
        if let Some(id) = self.registration.take() {
            let _ = self.connection.unregister_object(id);
        }
    }
}
pub fn install_files(data: &Path) -> Result<PathBuf, String> {
    let dest = data.join("gnome-shell/extensions").join(UUID);
    fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    for (name, bytes) in [
        (
            "extension.js",
            include_str!("../../../resources/gnome/routeswitcher@local/extension.js"),
        ),
        (
            "metadata.json",
            include_str!("../../../resources/gnome/routeswitcher@local/metadata.json"),
        ),
    ] {
        let mut next = tempfile::NamedTempFile::new_in(&dest).map_err(|e| e.to_string())?;
        next.write_all(bytes.as_bytes())
            .map_err(|e| e.to_string())?;
        next.as_file().sync_all().map_err(|e| e.to_string())?;
        next.persist(dest.join(name)).map_err(|e| e.to_string())?;
    }
    Ok(dest)
}
pub fn enable_panel() -> Result<(), String> {
    let source = gio::SettingsSchemaSource::default().ok_or("GNOME settings unavailable")?;
    if source.lookup("org.gnome.shell", true).is_none() {
        return Err("This indicator requires GNOME Shell".into());
    }
    let settings = gio::Settings::new("org.gnome.shell");
    let mut enabled: Vec<String> = settings
        .strv("enabled-extensions")
        .iter()
        .map(|s| s.to_string())
        .collect();
    if !enabled.iter().any(|s| s == UUID) {
        enabled.push(UUID.into());
    }
    settings
        .set_strv("enabled-extensions", enabled.as_slice())
        .map_err(|e| e.to_string())?;
    let disabled: Vec<String> = settings
        .strv("disabled-extensions")
        .iter()
        .filter(|s| s.as_str() != UUID)
        .map(|s| s.to_string())
        .collect();
    settings
        .set_strv("disabled-extensions", disabled.as_slice())
        .map_err(|e| e.to_string())?;
    gio::Settings::sync();
    Ok(())
}
pub fn install_panel(ui: &Rc<Ui>) {
    if ui.preview() || ui.busy.get() {
        return;
    }
    ui.worker(|_,_| {
        install_files(&glib::user_data_dir())?;
        Ok(())
    }, |u, result| match result {
        Ok(()) => u.notice("GNOME indicator installed and enabled. If it is new, log out and back in once to load it."),
        Err(e) => u.error(&format!("Could not install GNOME indicator: {e}")),
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[gtk::test]
    #[ignore = "requires a private GTK display and session bus"]
    fn bridge_direction_activation_and_lifecycle() {
        adw::init().unwrap();
        let home = tempfile::tempdir().unwrap();
        let app = adw::Application::builder()
            .application_id("local.routeswitcher.PanelTest")
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::build(
            &app,
            route_switcher_core::Service::with_home(home.path().to_owned()),
            &crate::Options::default(),
        );
        let m = Monitor::start(&ui, &app).unwrap();
        ui.monitor.replace(Some(m.clone()));
        let win = ui.win.clone();
        app.connect_activate(move |_| win.present());
        let conn = m.connection.clone();
        let dest = conn.unique_name().unwrap();
        glib::MainContext::default().block_on(async {
            let call = |method: &'static str, args: Option<glib::Variant>| {
                conn.call_future(
                    Some(&dest),
                    PATH,
                    IFACE,
                    method,
                    args.as_ref(),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                )
            };
            call("SetDirection", Some(("upload",).to_variant()))
                .await
                .unwrap();
            assert!(load_direction(&m.config));
            assert_eq!(ui.direction.selected(), 1);
            assert!(
                call("SetDirection", Some(("invalid",).to_variant()))
                    .await
                    .is_err()
            );
            m.rate.set(Some((2_000_000., 50_000.)));
            m.publish();
            let result = conn
                .call_future(
                    Some(&dest),
                    PATH,
                    "org.freedesktop.DBus.Properties",
                    "GetAll",
                    Some(&(IFACE,).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                )
                .await
                .unwrap();
            let props = result
                .child_value(0)
                .get::<BTreeMap<String, glib::Variant>>()
                .unwrap();
            assert_eq!(props["Label"].get::<String>().unwrap(), "50 kB/s");
            assert_eq!(props["Available"].get::<bool>(), Some(true));
            call("AttachPanel", None).await.unwrap();
            assert!(m.hold.borrow().is_some());
            ui.win.present();
            ui.busy.set(true);
            ui.win.close();
            ui.busy.set(false);
            assert!(!ui.win.is_visible());
            call("Activate", None).await.unwrap();
            assert!(ui.win.is_visible());
            ui.win.close();
            call("DetachPanel", None).await.unwrap();
            assert!(m.hold.borrow().is_none());
            assert!(
                !ui.win.is_visible(),
                "Panel disconnect must not open the window"
            );
            call("AttachPanel", None).await.unwrap();
            assert!(m.hold.borrow().is_some());
            assert!(
                !ui.win.is_visible(),
                "Panel reconnect must stay in the background"
            );
            call("Activate", None).await.unwrap();
            assert!(
                ui.win.is_visible(),
                "Explicit activation must still open the window"
            );
            call("DetachPanel", None).await.unwrap();
            assert!(
                ui.win.is_visible(),
                "Disconnect must preserve an already open window"
            );
            ui.win.close();
        });
    }
    #[test]
    fn preference_roundtrip_is_separate_from_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("indicator.json");
        assert!(!load_direction(&path));
        save_direction(&path, true).unwrap();
        assert!(load_direction(&path));
        save_direction(&path, false).unwrap();
        assert!(!load_direction(&path));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn extension_install_is_repeatable_and_contains_no_meter_logic() {
        let dir = tempfile::tempdir().unwrap();
        let dest = install_files(dir.path()).unwrap();
        assert_eq!(dest, install_files(dir.path()).unwrap());
        let source = fs::read_to_string(dest.join("extension.js")).unwrap();
        assert!(!source.contains("/sys/class/net"));
        assert!(source.contains("AttachPanel"));
        assert!(source.contains("DetachPanel"));
        let meta: serde_json::Value =
            serde_json::from_slice(&fs::read(dest.join("metadata.json")).unwrap()).unwrap();
        assert_eq!(meta["uuid"], UUID);
    }
}
