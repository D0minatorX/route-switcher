fn main() {
    if let Err(message) = route_switcher_core::helper::entry(std::env::args_os().skip(1)) {
        eprintln!("{message}");
        std::process::exit(1);
    }
}
