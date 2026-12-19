# Agent guide

These instructions apply throughout this repository. Follow the user's task scope
and preserve unrelated working-tree changes.

## Project context

Colimail is a desktop email client built with SvelteKit, Svelte 5, TypeScript,
Tauri 2, Rust, and SQLite through `sqlx`.

Read [README.md](README.md) for setup, [ARCHITECTURE.md](ARCHITECTURE.md) for the
source map, and [TESTING.md](TESTING.md) for test prerequisites. Read the affected
implementation before editing; source and configuration are authoritative when
documentation disagrees.

## Working style

- Respond in Chinese unless the user requests another language. Write code and
  comments in English and follow the surrounding formatting.
- Prefer straightforward code, descriptive names, and small, focused changes.
  Extract repeated logic when it makes the code easier to understand; avoid
  abstractions introduced only to reduce line count.
- Explain constraints and decisions in comments, rather than restating the code.
- Preserve behavior during cleanup, including error messages, side effects,
  confirmation dialogs, and failure recovery.
- Use the installed dependency APIs. Keep dependency upgrades separate from
  unrelated maintenance work.
- Inspect `git status` before editing. Do not overwrite, revert, or include
  unrelated user changes in a commit. Remove temporary files created for the task.
- Update the relevant existing document instead of adding duplicate guides or
  static test-count and performance claims.

## Implementation boundaries

- Keep mailbox page composition in `src/routes/+page.svelte`, actions in
  `src/routes/handlers/`, and lifecycle/state logic in `src/routes/lib/`.
  Use Svelte 5 runes and release event listeners and timers during cleanup.
- For asynchronous mail operations, retain account and folder context alongside
  the UID. Preserve optimistic updates, rollback, and selection behavior when
  requests fail or the user switches views.
- Register desktop Tauri commands in `src-tauri/src/main.rs` and export them from
  the appropriate command module. `lib.rs` exports alone do not register desktop
  commands. Keep frontend payloads and Rust serialized types consistent.
- Keep blocking IMAP/SMTP work off the async executor, following existing
  `spawn_blocking` patterns. Use the async database pool in `db.rs` for SQL.
- Database changes must support both fresh installations and existing databases
  through initialization/migrations in `src-tauri/src/db.rs`.
- Keep mailbox credentials, Supabase app sessions, and WalletConnect sessions
  distinct. Preserve keyring storage and encryption lock/unlock boundaries.
- Do not log or commit passwords, tokens, private keys, or private message content.
  Preserve local environment/OAuth configuration and release-signing settings.

## Verification

For frontend code changes, run from the repository root:

```sh
npm run check
npm run test:run
npm run build
```

For Rust changes, run from `src-tauri/`:

```sh
cargo fmt
cargo check
cargo clippy -- -D warnings
cargo test
```

Run relevant existing tests before and after a refactor. Add focused regression
tests for behavior changes or uncovered risks. For documentation-only edits,
check links, referenced paths, commands, and `git diff --check`; a full build is
unnecessary. Review the final diff for unintended changes.

Consult [TESTING.md](TESTING.md) before enabling ignored protocol tests or desktop
E2E tests. Some tests access real accounts or send mail. Use dedicated test data
and ensure any mail sending, remote deletion, or wallet transaction is within the
user-authorized scope. Mock-based tests do not prove desktop or server behavior.

Report what changed, checks actually run, and any failures or untested behavior.
Distinguish pre-existing problems from regressions. Commit or push when requested,
using explicit paths to keep unrelated changes out of the commit.
