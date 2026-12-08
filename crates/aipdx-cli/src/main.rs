//! `aipdx-cli`: headless scans and index statistics on top of `aipdx-core`.

// Only keeps cargo's unused-dependency warning quiet until the first subcommand calls
// into the core; remove it then.
use aipdx_core as _;

fn main() {
    println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
}
