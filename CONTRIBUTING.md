# Contributing to Colimail

Use [README.md](README.md) to set up the app. [docs/v2/DESIGN.md](docs/v2/DESIGN.md) describes how
it works, and [CLAUDE.md](CLAUDE.md) lists the rules that must not be broken and all checks.

## Workflow

1. Create a branch for a focused change.
2. Follow the existing code style. Use English for code and comments, meaningful names,
   and comments that explain constraints or decisions rather than repeat the code.
3. Add or update tests for changed behavior. Every bug fix gets a regression test.
4. Run the relevant checks and update documentation affected by the change.
5. Open a pull request describing the problem, resulting behavior, validation, and any limitations.

For frontend changes, run from `apps/desktop/`:

```sh
npm run check
npm run test:run
npm run build
```

For Rust changes, run from the repository root, after building the frontend once:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI runs the tests with [nextest](https://nexte.st) instead, which gives each one its own process.
They have to pass both ways.

Changes to anything that talks IMAP also need the Dovecot tests; see "Checks" in
[CLAUDE.md](CLAUDE.md#checks).

Do not commit credentials, signing keys, generated reports, or personal configuration.

## Manual checks

Use a test mailbox and check the affected workflow: account setup, sync, reading, search,
compose/reply/forward, drafts, attachments, or deletion.

## Issues and pull requests

For bugs, include the app version, OS, reproduction steps, expected and actual
behavior, and the logs exported from the settings. For proposals, explain the
user problem and expected behavior. Keep feedback respectful and constructive.

Use a descriptive commit message, such as `fix: preserve selection after sync`. Keep each pull
request focused and link related issues when available.
