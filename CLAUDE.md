# CLAUDE.md

Colimail is a desktop email client for Windows, macOS and Linux. Version 2 is a
rewrite of v1: an independent Rust mail engine with a Tauri 2 + React interface that reads only
from a local encrypted database. All development is done with Claude Code, so these
documents are the only memory shared between sessions.

Current status, loaded automatically:

@docs/v2/STATUS.md

## Documents

| File | Read it when |
| --- | --- |
| `docs/v2/PLAN.md` | Always, for the task you are about to do: scope, tasks, acceptance criteria |
| `docs/v2/DESIGN.md` | Before writing code: read the sections the task touches |
| `docs/v2/DECISIONS.md` | Before choosing or replacing a library or approach |
| `docs/v2/V1-LESSONS.md` | Before implementing sync, providers, OAuth, HTML display or encryption |

`docs/archive/` holds old marketing articles. Do not use their performance claims as facts.

## Session workflow

**Start**
1. Run `git status` and `git log --oneline -5`, and confirm that the branch is the one STATUS.md names. If there are
   uncommitted changes, find out what they are before touching anything.
2. Unless the user asks for something else, take the next task from STATUS.md and read its
   entry in PLAN.md. If the task needs something from the user, ask first.

**Work**
- Do one task at a time. Do not reopen decisions marked 已定 unless their switch condition
  is met or the user asks.
- If reality contradicts a document, fix the document in the same commit.

**Finish** (also when stopping early)
1. Run the checks below and verify every acceptance criterion. Tick the task in PLAN.md only
   if all of them were actually verified.
2. Update STATUS.md: next task, breakpoint, unverified items, handoff. Replace old content
   instead of appending, and keep it under about 60 lines.
3. Record new decisions in DECISIONS.md.
4. Commit code and documents together on that branch, with the task ID in the message, for example
   `feat(proto): add IMAP connection layer (P1-3)`.

Local commits on that branch for finished work are pre-approved. Pushing, merging, tagging and
opening pull requests need the user's request each time.

## Repository layout

| Path | Content |
| --- | --- |
| `crates/` | v2 mail engine |
| `tests/dovecot/` | IMAP servers in Docker for tests |
| `apps/desktop/` | v2 desktop app: React in `src/`, Tauri in `src-tauri/` |

The code of v1 is no longer here. Read it at the tag `v1.0.2`, for example
`git show v1.0.2:src-tauri/src/security.rs`. v1 gets no more fixes.

Older checkouts still have an ignored `src-tauri/` in the root with `colimail.key`, the private key
that signs updates, and `oauth2_credentials.json`. Git cannot restore them: never delete, print or
commit them, and never run `git clean -x`.

## Rules that must not be broken

- Nothing under `crates/` may depend on Tauri.
- The interface never waits for a mail server. It reads the local database and queues actions.
- Sync cursors and the data they describe are committed in one transaction.
- IMAP sequence numbers are never used as UIDs, and neither is exposed to the frontend.
- Email HTML never gets both `allow-scripts` and `allow-same-origin`.
- Passwords, tokens and keys never reach the frontend, logs, commits or the chat. Logs also
  exclude subjects, addresses and message content.
- A message whose delivery is uncertain is never resent automatically.
- Development builds never touch v1 user data: use the separate identifier, data directory
  and keyring service from DESIGN.md section 9.
- Never connect to a real mailbox without the user's consent for that run. Follow the real
  account rules in DESIGN.md section 11.
- Do not create `v*.*.*` tags without the user's request. They mark releases.

## Checks

v2, from the repository root. Build the frontend first, because compiling the Tauri crate
requires its output directory:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI runs the same tests with `cargo nextest`, each in a process of its own (DESIGN.md section 11,
D-118). It is not needed here, but a test must pass both ways.

The first build compiles OpenSSL and takes several minutes, so run it in the background. On
Windows it needs two tools besides MSVC:

- A complete Perl. The one bundled with Git lacks required modules. Set `OPENSSL_SRC_PERL` to
  the `perl.exe` of Strawberry Perl.
- NASM on `PATH`. Without it the build still succeeds, but OpenSSL silently drops its assembly
  code, including AES acceleration.

Tests against a real IMAP server need Docker. Run them after changing anything that talks IMAP:

```sh
docker compose -f tests/dovecot/compose.yaml up --detach --wait
COLIMAIL_TEST_IMAP=127.0.0.1 cargo test --workspace --exclude colimail-desktop --test dovecot -- --ignored
docker compose -f tests/dovecot/compose.yaml down
```

Frontend, from `apps/desktop/` (run `npm ci` first in a fresh checkout):

```sh
npm run check
npm run test:run
npm run build
```

To run the app, use `npm run tauri dev` from `apps/desktop/`. It keeps its data in the system
application data directory under `com.jiong.colimail.v2dev`; set `COLIMAIL_DATA_DIR` to use another
one (only one application at a time can use each) and `COLIMAIL_TRUST` to trust the certificate of a test server (DESIGN.md section 9). Pages come straight from Vite in
that mode, so the CSP is not applied. Check anything the CSP affects in the standalone build:
`npm run tauri build -- --debug`, then `target/debug/colimail-desktop`.

For documentation-only changes, check links and paths and run `git diff --check`.
Keep this section in sync with the real commands.

## Conventions

- Reply to the user in Chinese. Write code, comments and commit messages in English.
  Documents under `docs/v2/` are in Chinese.
- Read the code before making claims about it. Read a library's installed version or its
  documentation before using an API you are unsure about.
- Implement general solutions. Never hard-code values or special-case tests to make them pass.
- Every bug fix and every bug listed in V1-LESSONS.md gets a regression test.
- Report failures and unverified behavior plainly. Passing mock tests do not prove behavior
  against a real server or desktop.
- Remove temporary files when the task ends.
- Update an existing document instead of adding a new one.
