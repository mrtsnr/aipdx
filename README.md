# AIPDX

AIPDX is a desktop application for browsing the session transcripts that Claude Code stores on the local machine. It is written with Tauri 2, Rust and Svelte 5.

## Status

Early development. There is no release, and the application is not usable yet.

On `main` today:

- A Tauri application shell with placeholder pages.
- A Markdown rendering pipeline (markdown-it, Shiki, DOMPurify).
- A diagnostics page in debug builds.
- Continuous integration on Linux, macOS and Windows.

Reading transcripts, indexing and search are not implemented yet.

## Building from source

Requirements:

- Node.js 26.15.0 (`.nvmrc`)
- pnpm 10.32.1 (`packageManager` in `package.json`), for example through Corepack: `npm install -g corepack@0.37.0 && corepack enable`
- Rust 1.100.1 with `clippy` and `rustfmt` (`rust-version` in `Cargo.toml` is 1.99)
- Linux system packages, as listed in `.github/workflows/ci.yml`:
  - Ubuntu 24.04: `libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`
  - Fedora 44: `webkit2gtk4.1-devel dbus-devel gcc gcc-c++ make pkgconf-pkg-config`
  - Arch Linux: `webkit2gtk-4.1 dbus base-devel`
- For other systems, see the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

Commands:

```sh
pnpm install --frozen-lockfile
pnpm check
pnpm test
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
pnpm dev                        # development window
pnpm build:debug                # debug binary: target/debug/aipdx
pnpm tauri build --no-bundle    # release binary: target/release/aipdx
```

The repository checks that continuous integration runs are in `tools/`. They are Bash scripts that use coreutils (`timeout` among them), `git` and `cargo`. Beyond those:

- the scripts in `tools/ci/` need `jq`, all but the job selection (`select-jobs*.sh`);
- the advisory check and its test (`tools/ci/check-advisory-exceptions*.sh`) need Python 3.11 or later;
- the file gate check and its test (`tools/lints/check-fs-gate*.sh`) need `perl`;
- the clippy allow check and its test (`tools/lints/check-clippy-allows*.sh`) need `perl` with its `JSON::PP` module.

Installing dependencies downloads packages from the npm registry and crates.io. On its first run, `pnpm dev` (the Tauri CLI) downloads a helper library from GitHub into the user cache directory.

Continuous integration builds and tests on Ubuntu 24.04, type-checks on Fedora 44 and Arch Linux, and runs the core crate's tests on macOS and Windows.

## Repository layout

- `src/`: Svelte front end
- `src-tauri/`: Tauri application crate, configuration and icons
- `crates/aipdx-core/`: core library
- `crates/aipdx-cli/`: command-line tool
- `tools/`: scripts and data used by continuous integration
- `public/`: static files for the front end
- `.github/`: workflow and Dependabot configuration
- `.githooks/`: local Git hooks

## License

MIT; see [LICENSE](LICENSE).
