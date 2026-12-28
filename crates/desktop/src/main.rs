mod dialogs;
mod firewall;
mod flow;
mod geometry;
mod monitor;
mod smoke;
mod traffic;
mod ui;
mod updates;
use adw::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

#[derive(Clone, Default)]
struct Options {
    demo: bool,
    background: bool,
    theme: Theme,
    smoke: bool,
    output: Option<PathBuf>,
}
#[derive(Clone, Copy, Default)]
enum Theme {
    #[default]
    System,
    Dark,
    Light,
}
impl Theme {
    fn scheme(self) -> adw::ColorScheme {
        match self {
            Self::System => adw::ColorScheme::Default,
            Self::Dark => adw::ColorScheme::ForceDark,
            Self::Light => adw::ColorScheme::ForceLight,
        }
    }
}
const HELP: &str = "Usage: route-switcher [--demo] [--theme system|light|dark] [--smoke-test] [--snapshot-dir PATH]\n\n--background    Start the speed monitor without opening a window\n--demo          Preview sample connections with all mutations blocked\n--smoke-test    Check native screens and motion in demo mode, then quit\n--snapshot-dir  Export native demo screenshots and quit\n--install-panel Install and enable the native GNOME speed indicator\n--status --json Print connection, split tunnel and helper state as JSON\n--version       Print the release version";
fn parse(args: Vec<std::ffi::OsString>) -> Result<Options, String> {
    let mut args = args.into_iter();
    let mut opts = Options::default();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--demo") => opts.demo = true,
            Some("--background") => opts.background = true,
            Some("--smoke-test") => opts.smoke = true,
            Some("--theme") => {
                opts.theme = match args.next().as_deref().and_then(|v| v.to_str()) {
                    Some("system") => Theme::System,
                    Some("dark") => Theme::Dark,
                    Some("light") => Theme::Light,
                    _ => return Err("Expected --theme system, light or dark.".into()),
                }
            }
            Some("--snapshot-dir") => {
                let path = args
                    .next()
                    .filter(|v| !v.is_empty() && !v.as_encoded_bytes().starts_with(b"--"))
                    .ok_or("Expected a path after --snapshot-dir.")?;
                opts.output = Some(path.into());
            }
            _ => return Err(format!("Unknown argument {}.", arg.to_string_lossy())),
        }
    }
    if !opts.demo && (opts.output.is_some() || opts.smoke) {
        return Err("Snapshot export and smoke checks require --demo.".into());
    }
    Ok(opts)
}
fn main() -> glib::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 2 && args[0] == "--status" && args[1] == "--json" {
        println!("{}", route_switcher_core::Service::new().cli_status());
        return glib::ExitCode::SUCCESS;
    }
    if args.len() == 1 {
        if args[0] == "--install-panel" {
            match monitor::install_files(&glib::user_data_dir())
                .and_then(|_| monitor::enable_panel())
            {
                Ok(()) => {
                    println!(
                        "GNOME indicator installed and enabled. A new extension requires one logout and login."
                    );
                    return glib::ExitCode::SUCCESS;
                }
                Err(e) => {
                    eprintln!("Indicator installation failed: {e}");
                    return glib::ExitCode::FAILURE;
                }
            }
        }
        if args[0] == "--version" {
            println!("Route Switcher {}", env!("CARGO_PKG_VERSION"));
            return glib::ExitCode::SUCCESS;
        }
        if args[0] == "--help" || args[0] == "-h" {
            println!("{HELP}");
            return glib::ExitCode::SUCCESS;
        }
    }
    let opts = match parse(args) {
        Ok(opt) => opt,
        Err(e) => {
            eprintln!("{e}\n{HELP}");
            return glib::ExitCode::FAILURE;
        }
    };
    let home = if opts.demo {
        match tempfile::Builder::new()
            .prefix("route-switcher-demo-")
            .tempdir()
        {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("Cannot create a private preview home: {e}");
                return glib::ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let app = adw::Application::builder()
        .application_id("local.routeswitcher.App")
        .flags(if opts.demo {
            gio::ApplicationFlags::NON_UNIQUE | gio::ApplicationFlags::HANDLES_COMMAND_LINE
        } else {
            gio::ApplicationFlags::HANDLES_COMMAND_LINE
        })
        .build();
    // Every invocation must carry its own intent to the primary instance.
    // Otherwise a repeated --background launch becomes a normal activation.
    let background = Rc::new(Cell::new(false));
    let requested_background = background.clone();
    app.connect_command_line(move |app, command| {
        requested_background.set(command.arguments().iter().any(|arg| arg == "--background"));
        app.activate();
        requested_background.set(false);
        glib::ExitCode::SUCCESS
    });
    let launch_args = if opts.background {
        vec!["route-switcher", "--background"]
    } else {
        vec!["route-switcher"]
    };
    let state: Rc<RefCell<Option<Rc<ui::Ui>>>> = Rc::default();
    let failed = Rc::new(Cell::new(false));
    let failure = failed.clone();
    let slot = state.clone();
    app.connect_activate(move |app| {
        if let Some(ui) = slot.borrow().as_ref() {
            if !background.get() {
                ui.win.present();
            }
            return;
        }
        let svc = home
            .as_ref()
            .map(|d| route_switcher_core::Service::with_home(d.path().to_owned()))
            .unwrap_or_default();
        let ui = ui::Ui::build(app, svc, &opts);
        *slot.borrow_mut() = Some(ui.clone());
        if !opts.demo {
            match monitor::Monitor::start(&ui, app) {
                Ok(monitor) => {
                    ui.monitor.replace(Some(monitor));
                }
                Err(e) => ui.notice(&format!("Speed indicator unavailable: {e}")),
            }
        }
        if !background.get() {
            ui.win.present();
        } else {
            // Keep startup alive while GNOME attaches to the exported object.
            let hold = app.hold();
            glib::timeout_add_local_once(std::time::Duration::from_secs(30), move || drop(hold));
        }
        ui.refresh();
        if opts.smoke || opts.output.is_some() {
            smoke::start(&ui, app, opts.output.clone(), failure.clone());
        }
    });
    app.connect_shutdown(move |_| {
        state.take();
    });
    let status = app.run_with_args(&launch_args);
    if failed.get() {
        glib::ExitCode::FAILURE
    } else {
        status
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_snapshot_requires_demo() {
        for args in [
            vec!["--snapshot-dir", "/tmp"],
            vec!["--smoke-test"],
            vec!["--demo", "--snapshot-dir", "--smoke-test"],
            vec!["--theme", "red"],
        ] {
            assert!(parse(args.into_iter().map(Into::into).collect()).is_err());
        }
    }
}
