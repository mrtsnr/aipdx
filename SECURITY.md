# Security policy

## Supported versions

AIPDX has no releases yet. Only the `main` branch is supported, and fixes land there.

## Reporting a vulnerability

Report security problems privately through GitHub: open the **Security** tab of this repository and choose **Report a vulnerability** (GitHub's private vulnerability reporting). Do not put details of a vulnerability in a public issue, pull request or discussion. If you are not sure whether something is a security problem, report it privately anyway.

A useful report names the commit you tested, your platform, the steps to reproduce and what you expected to happen. Use synthetic transcripts and settings: do not send real session data, credentials or tokens.

## Scope

In scope is anything that breaks what the application is designed to promise, for example:

- the application, its webview or one of its workers making a network connection;
- reading a file the application must never read, such as Claude Code's credential file, SSH or GnuPG keys, browser profiles or shell histories, or opening a file outside the roots it is meant to read;
- running script in the webview from transcript or settings content, or getting around the navigation, new-window and download locks;
- transcript text reaching logs, error messages or crash output;
- a CI check described in the [README](README.md) that a change can get around without the check failing.

Out of scope:

- network use by development tools: package downloads from npm and crates.io, the helper library the Tauri CLI downloads on the first `pnpm dev` run, the local development server, and the advisory database that `cargo deny` fetches;
- vulnerabilities in a dependency that do not affect AIPDX; please report those to the dependency's maintainers.

## What to expect

AIPDX is an individual project maintained in spare time. Reports are handled on a best-effort basis, and there is no fixed time for a response or a fix. A confirmed problem is fixed on `main` and may be published as a GitHub security advisory, with credit to the reporter if they want it.
