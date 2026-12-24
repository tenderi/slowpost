# Slowpost

A small, self-hosted forum for a closed circle of friends, built for slow conversation instead of instant messaging.

- **Calm, at the pace you choose.** Posts appear as soon as they're sent. When there's a lot to read, an admin can switch to delivery in batches at fixed times of day (like 07:00 and 18:00); until its batch goes out, a post can still be edited or withdrawn. Without batches, anyone can hold their own posts for 5, 10 or 30 minutes to get the same window. A post can also be sent for later, to appear at a chosen time.
- **Humans only.** Members join by invitation, and the forum remembers who vouched for whom. Newcomers can be pointed to an introductions board. No passwords: sign in with an emailed link or a passkey.
- **Light moderation, on the record.** Members can quietly report a post to the admins, with a reason. Admins can delete a post, close a thread to new replies, rename or move it, and suspend a member. Each of those is written to a log the admins can read.
- **Admin powers only when needed.** A member can be linked to an admin account and switch to it from their profile, then back. Meanwhile the pages turn red and white and posts carry the admin account's name. Only admins can see who is behind it.
- **No popularity scores.** No likes, view counts, read receipts or online indicators. A reply is the only reaction. The one number beside a name is how many posts that member has written.
- **Signatures, if you want one.** A few lines of plain text under your posts, set in your profile. It stays out of quotes and emails.
- **Chronological, with an end.** The front page shows what's new since your last visit, and then says you're all caught up. Each thread you open from it leads to the next one, until the list you started with is done, even if more arrives meanwhile.
- **Private by default.** Nothing is visible without signing in, and search engines and AI crawlers are asked to stay out. Location data is stripped from every photo.
- **A bookmark for interruptions.** Stopped halfway through a long thread? Leave your one private bookmark there and Home offers the way back. It never changes what counts as read.
- **Thread notes.** Whoever starts a thread can pin a short note at its top ("where we are": decisions, dates, links) and choose whether others see it.
- **Email when you want it.** A daily or weekly digest, an email per delivery for threads you follow (yours can be followed for you), and replies by email if you configure a mailbox. Going away? Pause it all until a date, and come back to a summary on the front page instead of a backlog.
- **Yours to take away.** Search everything delivered, narrowed to a board or a person if you like (or list everything someone wrote), and download all you wrote as Markdown whenever you like.
- **Finnish and English.** The forum is Finnish by default; a button on every page switches the language, and members' choice carries over to their emails. Posts are marked as written in the forum's language, so browsers hyphenate and spell-check them correctly.
- **Two layouts.** Cards with the boards in a sidebar, or a classic forum: rows of unread threads with the board index on the front page, tables on boards, and authors in a column beside their posts. Each member chooses in their profile.
- **Your colours.** Pick a built-in theme (light, dark, high contrast and more) or write your own in a few lines of plain text: colours, fonts, corners, and the look of buttons and menus. Share it with the forum if you like. See [docs/THEMES.md](docs/THEMES.md).
- **Made for big screens.** The layout uses the whole browser window on a desktop or laptop. A member can make the reading text larger (posts and the writing box) without the columns changing.
- **Easy to run.** One binary (for x86_64 or 64-bit ARM, Raspberry Pi included), one SQLite file and one config file. Backups go to S3.

Sized for 10–100 members on the smallest cloud server you can buy. `docs/DESIGN.md` explains why it works this way.

## Try it locally

```sh
cargo build --release
cp config.example.toml config.toml      # base_url = "http://127.0.0.1:8080" for local use
./target/release/slowpost invite --admin   # prints a one-time link
./target/release/slowpost serve
```

Open the invite link, choose a name and give an email address. With no `[mail]` section in the config, the confirmation link is printed in the server log instead of sent.

## Run it for real

The [deployment guide](docs/DEPLOYMENT.md) covers a fresh Debian or Ubuntu server in about 30 minutes: HTTPS with Caddy, email through any SMTP relay, and continuous backups to S3.

## Commands

```
slowpost [--config <file>] serve                 run the forum (default)
slowpost [--config <file>] invite [--admin]      print a single-use invite link
slowpost [--config <file>] test-email <address>  check the mail relay
slowpost [--config <file>] check-config          print what the config says
slowpost [--config <file>] migrate               create or update the database
```

## Development

```sh
cargo test                                  # in-memory SQLite, a fake mailer and a fake clock
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

The code is in layers:

- `src/domain/` is pure code: the delivery schedule, Markdown rendering and sanitising, image metadata stripping, and validation.
- `src/service/` makes every state change, taking the time as a parameter.
- `themes/` holds the built-in themes; `src/domain/theme.rs` parses the theme format and turns it into CSS.
- `src/i18n/` holds the translations. Text in the source is English and is looked up in `fi.rs`; a test fails if any marked string has no Finnish entry.
- `src/web/` holds the server-rendered pages (maud) and a little optional JavaScript (`static/app.js`). Every page works without the script.

The schema starts in `migrations/0001_initial.sql`. Since the first deployment (December 2026), schema changes go in a new `migrations/000N_*.sql`, and migrations on `main` are never edited.

`AGENTS.md` has the working conventions for anyone, human or agent, changing the code.

## Licence

AGPL-3.0. If you run a modified version for others, share your changes.
