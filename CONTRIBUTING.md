# Contributing to Colimail

Use [README.md](README.md) to set up the app.

## Rules

- Nothing under `crates/` may depend on Tauri.
- The interface never waits for a mail server. It reads the local database and queues actions.
- Sync cursors and the data they describe are committed in one transaction.
- IMAP sequence numbers are never used as UIDs, and neither is exposed to the frontend.
- Email HTML never gets both `allow-scripts` and `allow-same-origin`.
- Passwords, tokens and keys never reach the frontend, logs or commits. Logs also exclude subjects,
  addresses and message content.
- A message whose delivery is uncertain is never resent automatically.

## Workflow

1. Create a branch for a focused change.
2. Follow the existing code style. Use English for code and comments, meaningful names,
   and short comments only where the code cannot show the reason.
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

Changes to anything that talks IMAP also need the Dovecot tests, which run in Docker:

```sh
docker compose -f tests/dovecot/compose.yaml up --detach --wait
COLIMAIL_TEST_IMAP=127.0.0.1 cargo test --workspace --exclude colimail-desktop --test dovecot -- --ignored
docker compose -f tests/dovecot/compose.yaml down
```

Changes to `crates/user-session/` or `supabase/` need the tests against the real services of Supabase:

```sh
docker compose -f tests/supabase/compose.yaml up --detach --wait
COLIMAIL_TEST_SUPABASE=127.0.0.1 cargo test -p user-session --test supabase -- --ignored
docker compose -f tests/supabase/compose.yaml down
```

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
