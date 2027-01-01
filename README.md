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
[native build tools that Tauri requires](https://v2.tauri.app/start/prerequisites/). The first build
compiles OpenSSL and takes several minutes. On Windows, this also needs:

- [Strawberry Perl](https://strawberryperl.com), because the Perl of Git lacks required modules. Set
  `OPENSSL_SRC_PERL` to its `perl.exe`.
- [NASM](https://www.nasm.us) on `PATH`. Without it, the build succeeds but AES is not accelerated.

From `apps/desktop/`:

```sh
npm ci
npm run tauri dev
```

Accounts with a password work without further configuration. Signing in to Google or Microsoft
needs your own OAuth client: copy `apps/desktop/oauth2_credentials.json.example` to
`oauth2_credentials.json`, fill it in, and set the environment variable
`COLIMAIL_OAUTH_CREDENTIALS` to its path. Git ignores files with that name.

These builds keep their data apart from the released application and do not update themselves.

To build the installers, set `TAURI_SIGNING_PRIVATE_KEY` to a key made with `npx tauri signer generate`
and `COLIMAIL_BUNDLED_OAUTH_CREDENTIALS` to the path of your OAuth credentials, and run:

```sh
npm run tauri build -- --config src-tauri/tauri.release.conf.json
```

They are written to `target/release/bundle/`.

## Find your way around

- `apps/desktop/`: the desktop app, React in `src/` and Tauri in `src-tauri/`.
- `crates/`: the mail engine, the command line tool `mail-cli` and the test servers.
- `supabase/`: what the server that knows the Colimail accounts needs, SQL and email templates.
- `tests/dovecot/` and `tests/supabase/`: servers in Docker for tests.
- [CONTRIBUTING.md](CONTRIBUTING.md): contribution workflow.
- [CHANGELOG.md](CHANGELOG.md): release history.

## License

Copyright 2025-2026 DaoDreamer and Colimail contributors. Website: [colimail.net](https://colimail.net).

The code is licensed under the [Apache License 2.0](LICENSE); see also [NOTICE](NOTICE). Versions up to
2.0.3 were released under the MIT License.

**The name "Colimail" and its icon are for the official version only.** A changed version that you
share needs another name and icon, see [TRADEMARKS.md](TRADEMARKS.md).
