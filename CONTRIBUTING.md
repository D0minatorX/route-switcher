# Contributing to Route Switcher

Thanks for helping make Linux networking easier to understand.

## Report a problem

Use the bug report template. Include your app version, Linux distribution, desktop version, expected behavior and steps to reproduce it. Remove personal addresses, Wi-Fi names and credentials from screenshots or logs before sharing.

## Suggest an improvement

Explain the networking task you want to make easier and what you expect to see. Screenshots or a small sketch help with UI changes.

## Work on the code

Install Rust, pkg-config and the GTK 4.20+/libadwaita development packages. Keep routing changes separate from UI cleanup and explain what you tested.

```sh
cargo fmt --all --check
cargo clippy --release --locked --workspace --all-targets -- -D warnings
cargo test --release --locked --workspace
cargo build --release --locked --workspace
```

The default tests use isolated fixtures. Do not change live routes or require administrator access just to run a test. Native UI tests need a private Wayland display; the published-release test is opt-in and uses the network. Preview mode (`--demo`) must remain read-only. Keep profile data compatible and preserve rollback behavior when changing networking code.
