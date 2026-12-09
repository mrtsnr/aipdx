# AIPDX

AIPDX is a desktop application that reads the session transcripts Claude Code stores on your machine and makes them browsable and searchable. It is designed as a read-only viewer that works on local files only: the application is built to make no network connections, so transcript content stays on the machine. It is built with Tauri 2, a Rust core and a Svelte 5 front end.

AIPDX is an independent project. It is not made by, endorsed by or affiliated with Anthropic. The name is also unrelated to the AI Portland community (aipdx.info).

## Status

**Early development. There is no release, and the application is not usable yet.**

What `main` contains today:

- The application shell: a Tauri window with placeholder pages (Days, Projects, Session, Search, Usage, Settings) behind a hash router. Each page shows only its title.
- The window, webview and network locks described under [Privacy and security design](#privacy-and-security-design).
- The Markdown pipeline that will render transcript text: markdown-it and Shiki code highlighting in a Web Worker, with DOMPurify cleaning the output on the main thread.
- A diagnostics page, compiled into debug builds only, that runs checks inside the real web engine (blocked network requests from the page and from workers, blocked inline scripts and `eval`, sanitizer cases, Markdown timing) and prints a PASS/FAIL table.
- Continuous integration: lint, tests, a release build and security checks on Linux, and the core crate's tests on macOS and Windows.

What does not exist yet: reading transcripts, the index, search, and every real screen. The core crate's modules for transcripts, the index, settings, pricing, file watching and export are empty placeholders.

In review (open pull requests, not on `main`): the file-opening gate that every file read will go through, and the first SQLite index schema with its migration framework.

### Roadmap

Planned, roughly in this order and without dates; plans can change:

- Read transcripts through the file-opening gate and build a local SQLite full-text index.
- Session list by day and by project, a transcript view, full-text search, and token counts with API-equivalent cost estimates per session.
- A read-only configuration view: for a chosen directory, what Claude Code actually loads (the effective value and source file of each setting, the CLAUDE.md import tree, agents, skills, commands, hooks and plugins).
- Linux packages, Flatpak first, and builds for Windows and macOS.
- Usage breakdowns by period and CSV export.

## Privacy and security design

Each statement below names the file that implements or checks it. "In review" marks work that is in an open pull request and not on `main`.

### No network access in the application

- The webview runs under a content security policy with `default-src 'none'` and a `connect-src` that allows only Tauri's IPC endpoints (`ipc:` and `http://ipc.localhost`). Scripts, fonts and workers load only from the application; styles from the application or inline; images from the application, `data:` and `blob:` URLs (`src-tauri/tauri.conf.json`).
- Responses that carry no policy of their own, such as module workers and the chunks they import, get `default-src 'none'; script-src 'self'`, because a worker does not inherit the policy of the page (`src-tauri/src/window.rs`).
- cargo-deny rejects a list of known network crates (HTTP, TLS, WebSocket, QUIC, DNS, clients of remote databases and message queues, telemetry, and the Tauri HTTP, updater, upload, WebSocket and localhost plugins) on five targets: Linux (x86-64 and ARM64), macOS (Apple silicon and Intel) and Windows (x86-64). A few network-capable crates are allowed only under named parents: D-Bus for the desktop portal, link opening and single-instance plugins, and libsoup as a dependency of the WebKitGTK webview (`deny.toml`).
- Clippy forbids socket, connection and host-name lookup APIs in the workspace crates, at a level that `#[allow]` cannot lift (`clippy.toml`, `Cargo.toml`). A CI script checks that no crate opts out of these rules (`tools/lints/check-lint-scope.sh`).
- The `net` features of `tokio` and `mio` reach the build through the single-instance plugin today. Their dependency trees are compared with recorded golden files, so a new path fails CI (`tools/golden/`).

What these checks do not cover: they recognise known crates and APIs by name, and they do not prove that the built application makes no network calls (the header of `deny.toml` says so). No system-call trace of the built binary runs in CI. The diagnostics page tests blocked requests inside the real web engine, but it is run by hand.

### Window and webview locks

- The main window is created in Rust. It may navigate only within the exact origin the application is served from (scheme, host and port); requests to open new windows are denied and downloads are refused (`src-tauri/src/window.rs`).
- The Tauri API is not exposed as a global, and the object prototype is frozen (`src-tauri/tauri.conf.json`).
- The webview gets Tauri's core default permissions and one debug-only command; no plugin permission is granted (`src-tauri/capabilities/default.json`). CI pins the security block of the configuration, including the policy above, and the capability files, and fails when another configuration file changes them (`tools/ci/check-csp.sh`, `tools/ci/check-capabilities.sh`).
- Release builds register no command. CI checks that the release binary and the front-end build carry none of the debug-only diagnostics code (`src-tauri/src/lib.rs`, `tools/ci/check-release-artifacts.sh`).
- Debug builds use their own identifier and data directory, so they never share data with an installed release build (`src-tauri/tauri.dev.conf.json`, `src-tauri/src/identity.rs`).

### Transcript text in the interface

- Markdown becomes HTML in a Web Worker with raw HTML disabled (`src/lib/markdown/renderer.ts`). The result is treated as untrusted and cleaned on the main thread against an allow list; links keep only `https:` URLs and in-page `#fragment` targets, and images are not allowed yet (`src/lib/markdown/sanitize.ts`).
- Messages from the worker carry error codes, never error text, because error text can quote transcript content (`src/lib/markdown/protocol.ts`). The interface records an error as a code and a component only (`src/lib/ipc.ts`).
- In review: a wrapper type for values that carry transcript text, whose debug and display output is a fixed placeholder, and parse errors that carry a position but no text.

### Files the application reads

- On `main`, the application reads no transcript or settings file yet. On Linux it reads graphics card details under `/sys/class/drm` and `/etc/prime-discrete` to choose WebKitGTK rendering workarounds (`src-tauri/src/render.rs`).
- In review: a single file-opening gate in the core crate. Transcripts are opened only by `.jsonl` names inside the `projects` directory of a known Claude Code configuration root, and the decision is checked against the file actually opened, after links are resolved. A deny list applies whatever the root: Claude Code's `.credentials.json`, SSH and GnuPG directories, cloud, container and code-hosting credential stores, browser profiles, shell and interpreter histories, Claude Code's prompt history (`history.jsonl`), private key files, and `/proc`, `/sys` and `/dev`. A lint checks that the core crate opens files only through the gate.
- Known limits of the gate, such as refusing every file on Windows for now, are described in its open pull requests.

### Checks in continuous integration

All of these run in `.github/workflows/ci.yml`:

- A secret scan of the full history with gitleaks, preceded by a check that the scanner and the repository configuration still report a synthetic token kept for this purpose (`tools/ci/gitleaks-self-check.sh`, `tools/gitleaks-fixture/`).
- cargo-deny checks of banned crates, licenses, sources (crates.io only) and security advisories (`deny.toml`).
- The configuration, capability, lint-scope, golden-tree and release-artifact checks above, `cargo fmt`, clippy with warnings as errors, the Rust and front-end tests, and a check that the generated TypeScript types match the Rust types (`tools/bindings/check-ts-bindings.sh`).
- Actions are pinned to commit SHAs, the workflow token can only read repository contents, and checkouts keep no credentials. The cargo-deny and gitleaks archives CI downloads are checked against pinned SHA-256 values.
- npm packages must be at least seven days old, must not lose provenance evidence between versions, may not run install scripts unless listed, and transitive dependencies may come from the registry only (`pnpm-workspace.yaml`).
- In review: running the file-gate lint in CI, and scanning both lock files for known vulnerabilities with osv-scanner.

### Development tools use the network

The application is built to make no network connections; the tools that build it do:

- `pnpm install` downloads packages from the npm registry, and Cargo downloads crates from crates.io. The `cargo deny` advisories check downloads the RustSec advisory database.
- On its first run, `pnpm dev` (the Tauri CLI) downloads a small GStreamer plugin, `libgsttauriasset`, from the tauri-apps releases on GitHub into the user cache directory (`~/.cache/tauri` on Linux). The CLI checks its SHA-256 hash, the application does not load it, and later runs reuse the cached copy. When this was measured with the Tauri CLI version in the lock file, `pnpm build:debug` and `pnpm tauri build --no-bundle` did not download it.
- `pnpm dev` serves the front end from a Vite development server on port 1420 (`vite.config.ts`). The development server runs the page without the content security policy (`src/lib/smoke/targets.test.ts`), so check network behaviour in a built binary, such as the one `pnpm build:debug` produces.
- Building installers (`pnpm tauri build` without `--no-bundle`) downloads further tools; CI does not build installers for that reason (`.github/workflows/ci.yml`).

## Building from source

### Requirements

| Tool | Version | Where it is set |
|---|---|---|
| Node.js | 26.15.0 | `.nvmrc`, `NODE_VERSION` in CI |
| pnpm | 10.32.1, through Corepack | `packageManager` in `package.json` |
| Rust | 1.100.1 with `clippy` and `rustfmt`; the workspace declares 1.99 as its minimum | `RUST_TOOLCHAIN` in CI, `rust-version` in `Cargo.toml` |
| jq | any recent version | used by the scripts in `tools/ci/` |
| gitleaks | 8.30.1 in CI | used by the pre-commit hook in `.githooks/` |
| cargo-deny | 0.20.2 in CI | `cargo deny` checks |

Node 26 no longer bundles Corepack; CI installs it with `npm install -g corepack@0.37.0 && corepack enable`.

Linux system packages, as CI installs them:

- Ubuntu 24.04: `sudo apt-get install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`
- Fedora 44: `sudo dnf install webkit2gtk4.1-devel dbus-devel gcc gcc-c++ make pkgconf-pkg-config`
- Arch Linux: `sudo pacman -S --needed webkit2gtk-4.1 dbus base-devel`

CI also installs git, archive tools and rustup in its Fedora and Arch Linux containers. For other systems, see the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

### Commands

These match the scripts in `package.json` and the steps in `.github/workflows/ci.yml`.

```sh
pnpm install --frozen-lockfile

# Front end
pnpm check        # svelte-check and TypeScript
pnpm test         # Vitest

# Rust
cargo fmt --all --check
env -u CLIPPY_CONF_DIR cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

# Repository checks
tools/ci/check-csp.sh
tools/ci/check-capabilities.sh
tools/lints/check-lint-scope.sh
cargo fetch --locked && tools/golden/cargo-tree-golden.sh
tools/bindings/check-ts-bindings.sh
cargo deny --locked check

# Run and build
pnpm dev                          # development window (see "Development tools use the network")
pnpm build:debug                  # debug binary, no installers: target/debug/aipdx
pnpm tauri build --no-bundle      # release binary, no installers: target/release/aipdx
tools/ci/check-release-artifacts.sh target/release/aipdx dist
```

There are no installer packages yet. The application has no link to the diagnostics page: in a debug build, open the web inspector and run `location.hash = '#/__smoke'`.

### Platforms

| Platform | What CI does today |
|---|---|
| Ubuntu 24.04 | The full lint and test run, and a release build without installers |
| Fedora 44, Arch Linux | Type-checks the Rust workspace (`cargo check`) and builds the front end |
| macOS, Windows | Runs the core crate's tests (`cargo test -p aipdx-core`) on pushes to `main` and on manual runs; the application is not built |

## Repository layout

| Path | Contents |
|---|---|
| `src/` | Svelte 5 front end: router, pages, Markdown pipeline, theme, interface text, diagnostics page |
| `src-tauri/` | Tauri adapter crate: window setup, commands, configuration, capabilities, icons |
| `crates/aipdx-core/` | Core library with no Tauri dependency; transcripts, index, settings and file access will live here |
| `crates/aipdx-cli/` | Command-line tool on top of the core crate (prints its version for now) |
| `tools/` | Scripts CI runs, golden dependency trees and the gitleaks test fixture |
| `public/` | Static files served with the front end |
| `.github/` | CI workflow and Dependabot configuration |
| `.githooks/` | Local commit-message and pre-commit hooks |
| `.cargo/` | Cargo environment settings (where the generated TypeScript types are written) |

## Contributing

AIPDX is at an early stage and maintained by one person. Bug reports and questions are welcome as issues; please open an issue to discuss a larger change before starting on it. Report security problems privately as described in [SECURITY.md](SECURITY.md).

- Commit messages follow Conventional Commits: `<type>(scope): <summary>`, with a subject of at most 100 characters.
- Enable the repository hooks with `git config core.hooksPath .githooks`. The commit-message hook checks the format; the pre-commit hook runs `gitleaks protect --staged`, so gitleaks has to be installed.
- Pull requests are merged with a merge commit; they are not squashed or rebased.

## License

MIT; see [LICENSE](LICENSE).
