mod install;
use std::{env, path::PathBuf, process};
fn run() -> Result<(), String> {
    let mut source = env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .ok_or("Missing executable directory")?
        .to_path_buf();
    let mut root = PathBuf::from("/");
    let mut helper_only = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" => {
                println!("route-switcher-install {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!(
                    "Usage: route-switcher-install --source DIR [--destdir DIR] [--helper-only]\nSystem installation requires normal administrator authorization."
                );
                return Ok(());
            }
            "--source" => {
                source = PathBuf::from(args.next().ok_or("--source requires a directory")?)
            }
            "--destdir" => {
                root = PathBuf::from(args.next().ok_or("--destdir requires a directory")?)
            }
            "--helper-only" => helper_only = true,
            _ => return Err(format!("Unknown argument: {arg}")),
        }
    }
    install::install(&source, &root, helper_only)?;
    println!(
        "{}",
        if helper_only {
            "System helper and authorization policy installed."
        } else {
            "Rust application, system helper and authorization policy installed."
        }
    );
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("Installation failed: {error}");
        process::exit(1);
    }
}
