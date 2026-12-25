# Colimail

Colimail is a desktop email client for Windows, macOS and Linux. An independent Rust mail engine
synchronizes mail into an encrypted local database, and the Tauri 2 + React interface reads only
from that database, so a slow server or no connection never blocks it.

It supports Gmail and Outlook/Microsoft 365 with OAuth, and GMX and other standard IMAP/SMTP
servers with a password.

All inboxes can be read together, mail is grouped into conversations, and everything that is done often
has a keyboard shortcut. The interface is in English and Chinese, light and dark.

Download it from the [latest release](https://github.com/daodreamer/colimail/releases/latest). The
installers have no paid certificate, so Windows and macOS warn before they start one for the first time.

> Version 2 is a complete rewrite. The source code of version 1 is at the tag
> [`v1.0.2`](https://github.com/daodreamer/colimail/tree/v1.0.2).

## Run locally

You need Node.js 24, [rustup](https://rustup.rs) (it installs the Rust version pinned in
`rust-toolchain.toml`) and the
[native build tools that Tauri requires](https://v2.tauri.app/start/prerequisites/). Windows also
needs Strawberry Perl and NASM to compile OpenSSL; see "Checks" in [CLAUDE.md](CLAUDE.md#checks).
The first build takes several minutes.

From `apps/desktop/`:

```sh
npm ci
npm run tauri dev
```

Accounts with a password work without further configuration. Signing in to Google or Microsoft
needs your own OAuth client: copy `apps/desktop/oauth2_credentials.json.example` to
`oauth2_credentials.json`, fill it in, and set the environment variable
`COLIMAIL_OAUTH_CREDENTIALS` to its path. Git ignores files with that name.

These builds keep their data apart from the released application and do not update themselves. How
to build the installers is in [DESIGN.md](docs/v2/DESIGN.md), section 12.

## Find your way around

- `apps/desktop/`: the desktop app, React in `src/` and Tauri in `src-tauri/`.
- `crates/`: the mail engine, the command line tool `mail-cli` and the test servers.
- `tests/dovecot/`: IMAP servers in Docker for tests.
- [docs/v2/](docs/v2/PLAN.md): plan, [design](docs/v2/DESIGN.md),
  [decisions](docs/v2/DECISIONS.md) and [status](docs/v2/STATUS.md), in Chinese.
- [CONTRIBUTING.md](CONTRIBUTING.md): contribution workflow.
- [CHANGELOG.md](CHANGELOG.md): release history.

Licensed under [MIT](LICENSE).
