//! `aipdx-cli`: headless scans and index statistics on top of `aipdx-core`.

// Linked ahead of the first subcommand so the binary already builds against the core.
use aipdx_core as _;

fn main() {
    println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
}
