# Working on Slowpost

Read this before changing anything. `CLAUDE.md` is a link to this file.

Before working on a live deployment, check the workspace's `../AGENTS.md` or `../CLAUDE.md` for the **Slowpost VPS** section. If you're in a nested worktree, look in the parent directory of the main checkout. Keep those notes outside this repository.

Slowpost is a small, invite-only forum: one Rust binary, one SQLite file and one config file. What it is and why: `README.md`. Every product decision, with reasons: `docs/DESIGN.md` (read its "Decisions" section). Running it on a server: `docs/DEPLOYMENT.md`.

## The repository is public

The repository is public. Never commit secrets, host names, IP addresses, real email addresses or anything about where an instance runs. Use `example.org` addresses in tests, docs and seed data (`admin@example.org`, `anna@example.org`).

## Checks

All three must pass before a commit. CI runs the same, plus `bash -n` on the deploy scripts.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests use in-memory SQLite, a fake mailer and a fake clock. There is no Docker and no Node; don't add either.

## Code layout

- `src/domain/`: pure code, with no I/O and no clock. Delivery schedule, Markdown rendering and sanitising, image metadata stripping, email reply parsing, WebAuthn verification, validation.
- `src/service/`: every state change and query. Functions that depend on time take `now: DateTime<Utc>` as a parameter, so tests control it. Never call `Utc::now()` anywhere: use `app.now()`, which reads the app's clock, and tests replace that clock.
- `src/web/`: axum handlers and maud pages. `layout.rs` has the page frame and shared pieces. `Ctx` (in `mod.rs`) loads what every page needs. The `Viewer` and `Admin` extractors require a session.
- `src/i18n/`: translations (see below).
- `src/scheduler.rs`: the 20-second background tick (delivery, follow emails, digests, link cleanup). `service/inbound.rs` has its own one-minute IMAP loop.
- `examples/sample.rs`: a throwaway forum with Finnish sample threads, in either layout (`cargo run --example sample -- 3 cards`).
- `static/`: `app.css` and `app.js`, embedded in the binary and served with a content hash.
- `migrations/`: the schema. `0001_initial.sql` is the schema as first deployed; later changes are numbered files after it.

## Rules that bite

- **One database connection.** The pool has `max_connections(1)`. Never use `app.db` while a transaction is open: it waits on itself forever. Run any reads you need before `begin()`.
- **Static SQL only** (sqlx 0.9). Build queries with `concat!` and macros. A dynamic string needs `sqlx::AssertSqlSafe(...)`, and must never contain user input; bind values instead.
- **The schema is frozen; add migrations.** An instance has run on real data since December 2026, so never edit a migration that is on `main`. sqlx checks the checksum of every applied migration and refuses to start if one changed, and deploy-on-merge would then roll the change back. Put each schema change in a new `migrations/000N_description.sql`, written so it can run on a database that has data in it. Then add its checksum to `tests/released-migrations.sha384` (`sha384sum` format); the test `released_migrations_never_change` fails if a pinned migration is edited, removed or missing from the list.
- **CSRF protection is the `cross_origin` middleware** (Sec-Fetch-Site / Origin), not tokens. Plain HTML forms must keep working without JavaScript.
- **Two layouts, one forum.** Members choose cards or Classic (`members.layout`), and both are here to stay. Every feature works in both and shows the same information, and router tests that touch a page run over both. A theme owns colour; a layout owns structure.
- **Desktop only.** The layout fills the browser window and has a 960 px minimum width. There is no phone layout, and none is wanted.
- **maud 0.28:** `Html` is the markup type, and escaped-already text goes through `Html::from_already_escaped`.
- **Delivery has two modes.** Instant (the default) delivers a post the moment it is sent. Batches (`settings.batched`) hold it until a delivery slot. Code that talks about delivery times must handle both: `Ctx::eta_label()` returns `None` in instant mode.

## Text and translations

The interface is in Finnish (the default) and English. Most posts will be in Finnish.

- Write UI text in English in the source and wrap it: `t("Save")`, or `tf("Joined {}", &[&x])` with `{}` placeholders. In maud: `(t("Save"))`.
- Emails use the recipient's language explicitly: `tr(lang, ...)` / `trf(lang, ...)`, with `lang = member.lang(settings.language)`.
- Service errors (`invalid("...")`, `forbidden("...")`) and notices (`go(path, Some("..."))`) stay English. The page translates them when it shows them, through `i18n::msg`.
- Every marked string needs an entry in `src/i18n/fi.rs`. The test `every_marked_string_has_a_finnish_translation` lists any that are missing, and `translations_keep_their_placeholders` checks that the `{}` count matches. Add new entries at the end of the table.
- The test can't see bare literals written directly in maud markup (`p { "Hello" }`). Don't write them: wrap the text in `t()`.
- `app.js` and `app.css` contain no words. Text the script shows comes from `data-` attributes that the server renders translated.
- Post text and the writing box carry `lang` = the forum's language (`i18n::content()`), not the reader's interface language.

## Tests

- `tests/common/mod.rs` builds the harness. `h()` sets up an English forum **in batch mode**, because most existing tests are about batches. `h_instant()` gives instant delivery. `h_mail()` turns on email in and out. `H` has helpers for members, boards, the clock (`set`, `advance`) and delivery.
- `tests/service.rs` covers the core flows, `tests/features.rs` the later features, and `tests/web.rs` the HTTP layer through the real router.
- New behaviour gets a test. A bug fix gets a test that fails without the fix.

## Trying it in a browser

```sh
cargo build
cp config.example.toml /tmp/demo/config.toml   # base_url = "http://127.0.0.1:8765", listen the same, data_dir = "/tmp/demo"
./target/debug/slowpost --config /tmp/demo/config.toml invite --admin
./target/debug/slowpost --config /tmp/demo/config.toml serve
```

With no `[mail]` section, every email (sign-in links included) is printed in the server log. Passkeys are offered only on localhost or HTTPS with a domain name.

## Documentation

Keep the docs true as you change things. Update them in the same commit:

- `README.md`: features and commands.
- `docs/DESIGN.md`: add a bullet to "Decisions" for any choice someone might later question, and tick or add items under "Scope".
- `CHANGELOG.md`: what members, admins or operators will notice, under the next version. A release's notes are its section, so a tag without one fails.
- `docs/DEPLOYMENT.md` and `config.example.toml`: anything an operator sees or sets.

## Working alongside other agents

- **Branches.** Work on a branch (or a `git worktree`), keep each change to one topic, and rebase on `main` before merging.
- **Likely merge conflicts.** Expect them in `src/i18n/fi.rs` (keep both sides' entries), new migration file numbers (renumber yours if `main` took the number), `static/app.css` and `docs/DESIGN.md`'s Decisions list.
- **Before pushing:** run the full checks after the rebase, not before it.
- **Commit messages:** a short summary line, then why. Say what was verified and what wasn't.
