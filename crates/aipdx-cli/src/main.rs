//! `aipdx-cli`: headless scans and index statistics on top of `aipdx-core`.

// All system access goes through the core crate, so this crate has no unsafe code,
// not even an `extern` declaration of a system function.
#![forbid(unsafe_code)]

// Only keeps cargo's unused-dependency warning quiet until the first subcommand calls
// into the core; remove it then.
use aipdx_core as _;

fn main() {
    println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
}
