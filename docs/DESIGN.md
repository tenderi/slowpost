# Slow forum — design document

Dec 19, 2026 · @Helge

See also [the proposed desktop forum redesign](FORUM-UX.md). The layout decisions below describe the current implementation.

## Purpose and principles

A small, self-hosted, open-source forum for a closed circle of friends, built for slow conversation instead of instant messaging. Target size is 10–100 members; it should feel as good with 10 as with 100. Anyone may deploy their own instance.

1. **Slow by design.** Calm is a rule of the system, not just a mood: notifications come as digests, there is nothing to refresh for, and threads reward thought over speed. Posts appear as soon as they're sent; when there is a lot to read, an admin can switch to delivery in batches (see “Pace”).
2. **Humans only.** Every member is vouched for by another member. Trust comes from people, not from bot detection.
3. **No popularity scores.** No likes, upvotes, view counts, follower counts, read receipts or online indicators. A reply is the only reaction. A member's post count is the one statistic shown.
4. **Chronological, with an end.** No feed algorithm. You see what is new since your last visit, and then you are caught up.
5. **Private by default.** Nothing is visible without logging in. No search-engine or AI-crawler indexing.
6. **No economic interest.** No ads, tracking, analytics or paid tiers. The project exists for community, not growth.
7. **Easy to run.** One binary, one SQLite file, one config file. A non-expert should be able to deploy and back it up in an evening.

## Non-goals

The project deliberately does not try to:

- Compete with public social media, Reddit or Discord
- Grow, go viral or attract strangers (no public sign-up, no discovery)
- Federate with other instances (maybe later, never required)
- Offer real-time chat, typing indicators or presence
- Make money in any form
- Scale past a few hundred members per instance

## Core concepts and features

The structure is the classic forum: boards hold threads, threads hold posts. Everything else serves reading and writing at a calm pace.

| Concept | What it is |
| --- | --- |
| Instance | One deployment for one community, with its own members and settings |
| Member | A vouched-for person with a display name, an avatar, an optional short bio and an optional signature |
| Board | A topic area (“General”, “Games”, “Food”); an admin creates them, there are few |
| Thread | A titled conversation inside a board, started by a member |
| Post | One message in a thread; Markdown text plus optional images |
| Digest | A periodic summary of new posts, delivered in the app and by email |

**Reading**

- Front page: “New since your last visit”, grouped by thread, with an explicit “You’re all caught up” end
- Per-thread read position, so you resume where you stopped
- Plain chronological order inside threads; no sorting by popularity
- Full-text search across the instance (SQLite FTS5)
- The interface in Finnish or English, switched with one button; Finnish by default

**Writing**

- Markdown with a live preview; long posts are welcome
- Quote part of an earlier post as a reply
- Edits after the first five minutes are marked as edited; with batches, a waiting post can be edited or withdrawn without a mark
- Drafts saved on the server, so a reply can be started on one computer and finished on another

**Email**

- Digest emails with the new posts in full
- Reply to a digest email to post in that thread
- Start a thread by emailing a board’s address

## Pace

By default a post appears the moment it is sent. A young, small forum is quiet, and waiting hours for an answer would feel broken rather than calm.

When the volume grows, an admin can switch to **delivery in batches** (Admin → Settings → Pace). Posts then go out at fixed times of day, not the moment they are written. That one rule removes the pull to refresh and the pressure to answer at once. Switching back to instant delivers whatever is waiting within a minute.

A post’s life with batches:

1. **Draft.** Saved on the server, visible only to the author.
2. **Waiting.** The author presses Send. The post is visible to them, marked “Delivered at 18:00”, and still freely editable or withdrawable.
3. **Delivered.** At the next delivery slot after a minimum hold time, all waiting posts go out together. Other members now see them.
4. **In the digest.** The next digest email includes it in full.

Without batches, steps 2 and 3 happen together when the author presses Send.

A post can also be **sent for later** (“Send later” beside Send): it waits, editable and withdrawable, until a chosen time up to 90 days ahead, and then goes out like any other: at once without batches (after the author's own hold, if they keep one), or with the first batch at or after that time.

Every rule is an instance setting with a gentle default, so each community can tune its own pace:

| Setting | Default | Notes |
| --- | --- | --- |
| Delivery | Instant | Or in batches at the delivery slots |
| Delivery slots | 07:00 and 18:00 | Batches only. Local time of the instance; 1–4 per day |
| Minimum hold | 30 min | Batches only. A post sent at 17:50 waits for the next slot |
| Digest email | Daily, 07:00 | Members can choose daily, weekly or off |
| Posts per thread per day | No limit | Optional cap, e.g. 1, for very slow communities |
| Push notifications | None | By design; email digests are the only notification |

With batches, an admin can deliver an announcement immediately, for practical matters like “the server moves tonight”. Ordinary members cannot skip the queue.

## Membership, invites and humans-only

Members join only by invitation, and every member is recorded as vouched for by the person who invited them. At this scale, a friend saying “I know her” is a stronger guarantee than any bot detection.

- **Invite links.** A member creates a single-use link that expires after 7 days. The new member picks a display name that nobody else has and signs in. A day before an unused link expires, its maker gets one email reminder.
- **Invite tree.** The app keeps who invited whom. Admins can see the tree; it gives accountability without surveillance.
- **Invite quota.** Optional per-member limit (for example 3 open invites), so growth stays deliberate.
- **Roles.** Two roles only: member and admin. Admins manage boards, settings, invites and removals. A member can be linked to an admin account and switch to it when needed.
- **Removal.** An admin can suspend or remove a member. Their posts stay, shown under their name, unless the member asks for them to be deleted. What they had waiting for delivery turns back into drafts. A member can also leave, and come back later with a new invite.
- **Sign-in.** Passwordless email magic links by default; passkeys as an option. No passwords to store or leak.
- **Human content.** Posts written with AI cannot be reliably detected, so the rule is a stated community norm in the instance’s About page, not a technical check. The app itself contains no AI features and exposes no public API for bots.

## Images and uploads

Images are resized to a sensible size on upload by default, with a per-image “keep full quality” option for art, photography and similar posts. Images are the only thing that makes storage grow, so the default keeps it small.

| Step | Default behaviour | With “keep full quality” |
| --- | --- | --- |
| Accepted formats | JPEG, PNG, WebP, HEIC | Same |
| Size limit | 20 MB per file | 50 MB per file (instance setting) |
| Largest image | 65 megapixels | Same |
| Resize | Longest edge 2048 px | Original kept as uploaded |
| Re-encode | WebP or JPEG, quality \~82 | Not re-encoded |
| Metadata | EXIF stripped, including GPS location | EXIF stripped, including GPS location |
| Thumbnail | 480 px, shown inline in the post | Same; full image opens on click |

- Location data is always stripped, even at full quality, because a phone photo can reveal where someone lives.
- Files live on disk under the data directory and are served through the app after a login check, never from a public URL.
- An admin can set a per-member storage quota and see total storage use on the settings page.
- Other attachments (PDFs, audio) are out of scope for v0.1.

## Data model

A post’s `delivered_at` is the heart of the slowness: other members see a post only once it is set. The sketch below was the starting point; `migrations/0001_initial.sql` is the real schema, and “Decisions” at the end lists where it differs and why.

```sql
CREATE TABLE members (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  display_name TEXT NOT NULL,
  bio TEXT,
  avatar_upload_id INTEGER REFERENCES uploads(id),
  role TEXT NOT NULL DEFAULT 'member',        -- 'member' | 'admin'
  invited_by INTEGER REFERENCES members(id),  -- the invite tree
  digest TEXT NOT NULL DEFAULT 'daily',       -- 'daily' | 'weekly' | 'off'
  status TEXT NOT NULL DEFAULT 'active',      -- 'active' | 'suspended'
  created_at TEXT NOT NULL
);

CREATE TABLE invites (
  id INTEGER PRIMARY KEY,
  token_hash TEXT NOT NULL UNIQUE,
  created_by INTEGER NOT NULL REFERENCES members(id),
  expires_at TEXT NOT NULL,
  used_by INTEGER REFERENCES members(id)
);

CREATE TABLE boards (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  description TEXT,
  position INTEGER NOT NULL
);

CREATE TABLE threads (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES boards(id),
  title TEXT NOT NULL,
  created_by INTEGER NOT NULL REFERENCES members(id),
  last_delivered_at TEXT                      -- for "new since last visit"
);

CREATE TABLE posts (
  id INTEGER PRIMARY KEY,
  thread_id INTEGER NOT NULL REFERENCES threads(id),
  author_id INTEGER NOT NULL REFERENCES members(id),
  body_md TEXT NOT NULL,
  status TEXT NOT NULL,                       -- 'draft' | 'waiting' | 'delivered' | 'withdrawn'
  sent_at TEXT,                               -- author pressed Send
  delivered_at TEXT,                          -- set by the delivery job
  edited_at TEXT
);

CREATE TABLE uploads (
  id INTEGER PRIMARY KEY,
  owner_id INTEGER NOT NULL REFERENCES members(id),
  post_id INTEGER REFERENCES posts(id),
  path TEXT NOT NULL,
  thumb_path TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  full_quality INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE read_marks (
  member_id INTEGER NOT NULL REFERENCES members(id),
  thread_id INTEGER NOT NULL REFERENCES threads(id),
  last_read_post_id INTEGER NOT NULL,
  PRIMARY KEY (member_id, thread_id)
);

CREATE TABLE settings (
  key TEXT PRIMARY KEY,                       -- delivery slots, hold time, limits
  value TEXT NOT NULL
);

CREATE VIRTUAL TABLE posts_fts USING fts5(body_md, content='posts', content_rowid='id');
```

Sessions and magic-link tokens can live in a small extra table or in signed cookies; that choice can wait until implementation.

## Architecture and tech stack

The whole forum is one self-contained binary and one SQLite file on a small server. Only outgoing mail and backups leave the machine.

*Diagram: One binary and one SQLite file run the whole forum (architecture · one server, three outside services)*

A scheduler inside the binary (`src/scheduler.rs`) wakes every 20 seconds. It delivers waiting posts whose slot has come (with batches), sends follow emails and digests that are due, and clears expired links. Deliveries also have a loop of their own, so a slow mail server doesn't hold up posts. If a reply mailbox is configured, a second task reads it every minute. Backups stream from the data directory to S3.

| Part | Choice | Why |
| --- | --- | --- |
| Language | Rust (decided, see Decisions) | Single static binary, low memory, easy cross-compiling |
| Pages | Server-rendered HTML, minimal JavaScript | Fast, works without a build step, nothing to break |
| Database | SQLite in WAL mode, FTS5 for search | Zero administration; one file to back up |
| Scheduling | In-process timer for delivery slots and digests | No cron or queue service to run |
| Markdown | A CommonMark library with HTML sanitising | Safe rendering of member posts |
| Sign-in | Email magic links and passkeys | No passwords stored |
| Assets | Templates, CSS and migrations embedded in the binary | Deploy = copy one file |
| Licence | AGPL-3.0 | Hosted forks must share their changes |

## Deployment, operations and backups

The reference deployment is the smallest UpCloud Starter server (1 core, 1 GB RAM, 10 GB disk, about €3/month), with backups going to AWS S3. That is ample for 100 members of a text-first forum.

**Server**

- Debian or Ubuntu, the app as a systemd service under its own user (no Docker image is shipped; the static binary doesn’t need one)
- Caddy in front for automatic HTTPS, or any reverse proxy (the app can listen on a Unix socket)
- Data directory: `forum.db`, `uploads/`, `config.toml`
- Upgrades: replace the binary and restart; schema migrations are embedded and run at startup
- Releases: static musl binaries for x86_64 and 64-bit ARM (aarch64), each built natively on its own GitHub runner

**Email**

- Outgoing: any SMTP relay (UpCloud does not need to run a mail server)
- Incoming replies: the app polls one IMAP mailbox and matches replies by a per-member, per-thread address token

**Backups to S3** (region eu-north-1, Stockholm)

| What | Tool | When | Retention |
| --- | --- | --- | --- |
| SQLite database | Litestream | Continuous; sync interval 1–5 min | Snapshots kept 30 days |
| Uploads directory | restic, encrypted and deduplicated | Nightly | 7 daily, 4 weekly, 6 monthly |
| Config file | restic, with the uploads | Nightly | Same as uploads |

- A dedicated IAM user that reaches only the one bucket. It has to be able to delete there: both tools remove what they no longer need
- Bucket versioning on, so what a compromised server deletes can be brought back
- An S3 lifecycle rule to expire old versions after 90 days, so costs stay at cents per month. A break-in has to be noticed within that time, and not from Admin → Health, which believes the server
- The repo ships `litestream.yml`, a restic systemd timer, and a `restore.sh` that rebuilds an instance on a fresh server
- The keys to the backups, and `config.toml` with the mail settings, are kept off the server in AWS Secrets Manager (`deploy/secrets.sh`)
- Test the restore on a fresh server before inviting anyone, and again a couple of times a year

## Scope: v0.1 and later

v0.1 is done when about ten friends can use it daily without help, and it can be restored from S3 onto a fresh server.

**v0.1**

- [x] Invite links, magic-link sign-in, member and admin roles
- [x] Boards, threads, posts in Markdown with preview
- [x] Delivery slots and minimum hold; waiting posts editable and withdrawable (an option since: instant delivery is the default)
- [x] “New since your last visit” front page and per-thread read position
- [x] Image upload with resize, EXIF stripping and the full-quality option
- [x] Daily digest email (outgoing only)
- [x] Admin settings page for slots, hold time and limits
- [x] Litestream and restic configs, `restore.sh`
- [ ] A tested restore onto a fresh server (needs a real server and bucket)
- [x] README with a 30-minute deployment guide; AGPL-3.0 licence

Also in v0.1, pulled forward from Later because they were small: weekly digests, the posts-per-thread-per-day cap, invite quotas and the admin's invite tree view.

**Later**

- [x] Reply by email (IMAP polling), and new threads by email
- [x] Full-text search
- [x] Weekly digest and per-thread mute or follow
- [x] Optional posts-per-thread-per-day cap
- [x] Passkeys
- [x] Invite tree view and invite quotas
- [x] Data export for members (their own posts as Markdown) and for admins (whole instance)
- [x] Finnish (other languages: add a table like `src/i18n/fi.rs`)

- [x] Thread notes (optional, controlled by the thread's starter)
- [x] Themes: built-in presets and member-written themes in a small key = value format (`docs/THEMES.md`)
- [x] Away mode: pause emails until a date, then a summary on Home
- [x] Admin alter egos: ordinary members linked to an admin account, with admin mode when needed

Also built after v0.1: changing your address (confirmed by the new one), signing out everywhere, leaving the forum (optionally taking your posts), a sign-in email rate limit, one-click unsubscribe, deleting images taken out of a post, and admins renaming and moving threads.

Ideas beyond this scope, not yet agreed: [docs/IDEAS.md](IDEAS.md).

## Open questions

All of these were answered while building v0.1. See “Decisions” below.

- **Name.** The project and its repository need a name.
- **Language.** Go or Rust? Go gives faster iteration and simple cross-compiling; Rust gives stronger guarantees. Either works at this scale.
- **Delivery slots.** Are two slots a day right, or should the default be slower (once a day) or faster (four times)?
- **Editing after delivery.** Allow it freely with an “edited” mark, or only within a time window?
- **HEIC support.** Decoding iPhone photos needs libheif, which complicates a single static binary. Convert in the browser instead?
- **Leaving members.** When someone leaves, do their posts stay, become anonymous, or get deleted by default?
- **Federation.** Should two friend groups ever be able to link instances, or is each instance an island for good?

## Proposed reading changes

The [forum redesign](FORUM-UX.md) records the design agreed for prototyping.

**Done (December 2026).** A delivery cutoff is carried through a reading session, so readers
can finish while new posts arrive. The whole conversation is always shown.

**Done (December 2026).** A single private bookmark for interruptions,
independent of read marks and email eligibility (`bookmarks`, migration 0005).

## Decisions

Made while building v0.1 (December 2026). Each can be revisited; this records why things are the way they are.

- **Name: Slowpost.** After the repository.
- **Delivery: instant by default, batches optional (December 2026).** A small forum starts quiet; waiting hours for a reply then feels broken rather than calm. Posts therefore appear at once unless an admin chooses batches (Admin → Settings → Pace). The batch machinery (slots, hold, waiting posts, withdraw) is unchanged and only applies in that mode; switching back to instant delivers anything waiting on the scheduler's next tick. Without batches there is no window to fix a post before others see it, so edits in the first five minutes after delivery aren't marked as edits.
- **Finnish first.** Most posts will be in Finnish, so the forum's language defaults to Finnish, and post text and the writing box carry `lang` set to the forum's language (not the reader's interface language) for hyphenation and spellchecking. Search turns off `unicode61`'s diacritic folding, so ä and ö stay apart from a and o, which are separate letters in Finnish (`saa` and `sää` are different words). The About page has a text per language. Board names are written once, by the admin.
- **Layout: the whole window.** Desktop and laptop first: no maximum width; the sidebar scales between 210 and 300 px, post text grows with the window, and lists of short items (unread cards, members) flow into columns.
- **Language: Rust.** One static musl binary, low memory on a 1 GB server, and the same stack as the author's other small services (axum, maud, sqlx). No Node, no build step for the pages.
- **Delivery slots (batches): 07:00 and 18:00 by default.** Each instance changes them on the settings page (1–4 a day). A post that misses a slot because the server was down goes out on the next scheduler tick, not at the next slot.
- **Editing after delivery: allowed at any time, marked “edited”** after a five-minute grace for typos. Editing a waiting post leaves no mark: nobody has seen it.
- **Withdrawing returns a post to drafts** rather than deleting it. If the member already has a reply draft in that thread, the two are merged, so no text is lost.
- **HEIC: not decoded.** libheif would break the single static binary. The upload field accepts only JPEG, PNG and WebP, which makes iPhones convert photos to JPEG as they upload. A HEIC file that gets through anyway is refused with instructions.
- **Image formats.** Resized images become JPEG at quality 82, or lossless WebP if they have real transparency (the encoder in the pure-Rust image library has no lossy WebP). Full-quality originals keep their format and pixels. Of the file, only the parts that hold the picture and its colours are kept (ICC profiles among them). Everything else goes, known or not, and so does what follows the picture’s end, where phones put a second picture or a video. The orientation goes back in as a one-tag EXIF block, so portrait photos stay upright; Chromium doesn’t heed it in a WebP. Images stored before a change to these rules are cleaned once, at the first tick (`clean_stored_once`).
- **Leaving members: posts stay** under their name. Removing a member signs them out and cancels their open invites. On request, an admin can delete all their posts. Each delivered post leaves a “deleted” placeholder, and undelivered ones simply go.
- **Federation: not now.** Each instance is an island. Nothing in the design rules out linking later.
- **Sign-in links need a button press.** Opening the emailed link shows a page with a Sign in button, and only the POST spends the link. Mail scanners that fetch every link would otherwise burn it.
- **Joining confirms the address first.** The invite page asks for a name and an email address. The member row is created only when the emailed confirmation link is used.
- **CSRF: browser fetch metadata, not tokens.** State-changing requests are refused when `Sec-Fetch-Site` (or, failing that, `Origin`) says they came from another site, on top of SameSite=Lax cookies. Plain HTML forms keep working without JavaScript.
- **What the browser keeps and shows is the forum's own (December 2026).** Over HTTPS the session cookie is `__Host-slowpost_session`, which browsers accept only from the forum's own host, so another site on the same domain can't replace it. Sessions under the old name move over until April 2027. A `?notice=` or `?error=` is shown only when `Sec-Fetch-Site` says the forum sent the browser there. Old browsers, and most without HTTPS, don't send that header; there the `Referer` has to be a page of the forum's. A link in a post still can, but its writer is named beside it. Signing out leads to a page that loads `/signed-out.css`, an empty file whose `Clear-Site-Data` header clears the pages the browser kept, so Back shows nothing private. On the page itself the header comes too early: Chromium keeps the page being left only once the next one is there. `Cache-Control: no-store` on every page would do that too, but some browsers might then drop unsaved text on an ordinary Back.
- **An invite brings back someone who left, but not someone an admin shut out (December 2026).** Whoever left on their own uses a new invite with the same address, and has their old account again: its name, its posts if they weren't deleted, and its place in the invite tree. Their role is the one the invite gives, so an admin who left isn't one again through a member's invite. Digests stay off, as leaving turned them off. Any member can make an invite, so one mustn't undo an admin's decision: someone an admin removed needs an admin's Reactivate. Both have the status `removed`. `members.left_at` (migration 0020) tells them apart: leaving sets it, and any other change of status clears it. The admin log can't, since it began only with migration 0004. Whoever left before 0020 can't be told from someone removed, so an admin lets them back in too. Admin → Members says which it was and offers Remove for someone who has left too, so that an invite no longer brings them back. A request to leave does nothing once an admin has acted. The page says the same to everyone who uses an invite; only the email says what became of it.
- **No two members have the same name (December 2026).** A name is all that tells readers who wrote a post. Capitals, unseen characters and other ways of writing the same letter make no difference. The names of members who have left are taken too, because their posts still carry them. Two members who already shared a name keep it until they change it, and then can't take it again. The invite page refuses the name of a member at once, whatever address is typed. For the name of someone who has left, only the emailed link says so: otherwise the page would tell a stranger which address is theirs.
- **Everyone sees that a member is suspended (December 2026).** The member list shows it next to the name. In a small group people notice when someone goes quiet, and a plain word is better than guessing.
- **The daily cap counts a post on the day it's meant for (December 2026).** That is the day it was sent, or the one chosen with "send later", so scheduling can't pile several posts onto one day. "Post now" on one meant for another day moves it to this one, if there's room. The day a batch delivers it doesn't matter: a post sent in the evening mustn't use up the next day.
- **A change is finished even if its sender hangs up (December 2026).** The server drops a request's work when its connection closes, which could cut a change in half: files without a row, a thread without posts. Every request that isn't a GET runs on a task of its own instead, and a stop waits for these too, within its ten seconds. Nothing deletes files the database doesn't know of: started by mistake with an empty database, such a cleanup would delete every image.
- **An address is looked up as typed, then letter by letter (December 2026).** Addresses are now saved with each "ä" as one character. Older ones may have it as two, and stay as they are: mail goes to them as they're written, and rewriting could make two members' addresses the same. So whoever has the address exactly as typed comes first, then whoever has it in the other spelling.
- **Only admins learn whose an address is (December 2026).** Asking to change to an address that is taken, or to join with one, looks like any other request, and its owner gets the email. Otherwise any member could try out addresses, with one invite of their own if need be, and find out who is here and who has two accounts. A person who forgot that they're a member reads it in that email.
- **Digests skip what you’ve already read** on the site, as well as your own posts. A failed send keeps the member’s place, so the next digest carries the posts.
- **A digest never brings a backlog (December 2026).** Turning digests on, or being let back in after a suspension, starts them from that moment, as coming back from being away does. What was posted meanwhile is unread on Home. Emails that start again after a bounce are different: the member wanted them all along, so the next digest carries what's still unread.
- **Board index.** Keep boards in a single table in the administrator's order. The latest title resumes at the first unread post. Author and time belong to the same latest delivered post, using sequence to settle batch ties and skipping deleted posts. An empty board and a board with only deleted placeholders both have no post to show. Enter opens the selected board so every row works the same way, even without a latest post.
- **Desktop first.** The layout is a header, a sidebar (boards with unread counts, the next delivery when batches are on, your queue) and a main column; writing uses a side-by-side editor and preview. There is no phone layout: pages have a minimum width of 960 px. Keyboard shortcuts (`?` lists them) cover reading and writing.
- **One place on the page answers Enter (December 2026).** The `j`/`k` selection and the browser's focus are separate, and Enter used to open the selected thread even with a link in focus. Opening a thread marks it read, so a wrong one costs the reader their place. Whichever moved last wins: moving the focus to a control clears the selection, and `j` or `k` takes the focus off the control and goes on from there. A text field keeps the selection, so `q`, Esc, `j` still works through a thread.
- **The way back is on the page, in both layouts (December 2026).** Boards and threads have the same breadcrumbs above and below, after the writing box on a thread, because a reader who comes by email has never seen the board and the classic layout has no sidebar. Breadcrumbs lead to live pages: going back to a board ends the reading round, and Home starts a new one. Each place has one name in both layouts: Home (Etusivu) and Boards (Keskustelualueet).
- **Both layouts say the same things (December 2026).** Choosing a layout should never cost a member information, so neither may leave something out: both name who started a thread and when, who wrote last and how much is new, and both end Home with “Mark listed threads as read”. On a caught-up Home the page names the next delivery, so the sidebar or masthead doesn’t. Classic keeps lists and reading within 1400 px, but the writing box and preview use the whole window as in cards.
- **A post count, and no other statistic (December 2026).** Beside each name a thread shows how many posts that member has written on the whole forum. The layout discussion (issue #3) had agreed to keep statistics off posts; the maintainer allows this one. Drafts, waiting and deleted posts don’t count, so the number gives away nothing private. The join date stays on the members page.
- **Signatures follow the profile (December 2026).** Up to 200 characters on three lines of plain text, under the author’s posts in threads. It is not part of the post, so changing or clearing it applies everywhere at once, and it stays out of quotes, search, print, digests and follow emails.
- **The header scrolls away.** A sticky header hid linked posts and the unread divider and reduced reading space. The sidebar stays visible, and `/`, `g n` and `?` work mid-thread. Revisit a sticky header only if readers miss it in the prototype.
- **Quoting never costs the writer anything (December 2026).** The Quote link and `q` used to load the page again, which dropped writing that wasn't saved yet. Now both ask the server for the quotation (`/p/{id}/quote`, which moves no read mark) and add it to the end of the reply as it is when the answer arrives. The reply's own text isn't changed, not even spaces at its end. If the quotation doesn't come, a message beside the post says so and offers to try again, and the page is never left. Without scripting the link still loads the page with the quotation added to the saved draft. The introduction ("Anna wrote:") is in the forum's language, not the reader's, because it becomes part of a post. A quoted footnote gets a label with the post's number in it (`[^1]` becomes `[^p12-1]`): two notes with one label are one note to Markdown, and the reply's own would lose to the quoted one.
- **Follow means email per delivery; mute means silence.** A followed thread is emailed after each delivery and kept out of the digest; a muted one is kept out of “New” and the digest but stays on its board. Following starts from the moment you follow, never from the backlog.
- **Reply by email uses per-member plus-addresses.** Each member gets a private `forum+TOKEN@…` address per thread (and per board, for new threads). A message is accepted only if it comes from that member's own address, and it becomes a post like any other (on the forum at once, or waiting for its batch), with a confirmation email that links to it. Quoted text and signatures are cut off; images become attachments of the post; automatic mail is ignored. Handled messages are deleted from the mailbox.
- **Search covers delivered posts only** (SQLite FTS5, every word must match, as a prefix), plus thread titles, where every word must appear, also inside a longer one: Finnish is full of compounds. Drafts and waiting posts never show up for anyone. Search can be narrowed to one board and one author, and sorted newest first instead of by best match. With a board or author chosen and no words, it lists every delivered post there, newest first, which is how to find everything someone wrote (December 2026). An unknown board or author in the URL matches nothing rather than being ignored, so a stale link never silently widens a search. An author filter leaves thread titles out, since a title isn't anyone's post.
- **Leaving is self-service.** A member can leave on their own and choose whether their posts go too; the last admin can't leave.
- **Exports are Markdown, not a database dump.** A member gets everything they wrote, drafts included; an admin gets every delivered post, the public images, the member list and the About text, but never others' drafts. Backups are a separate matter (Litestream and restic).
- **Passkeys are hand-rolled WebAuthn, without OpenSSL,** so the binary stays static: a small CBOR reader, and signature checks for ES256 (`p256`), EdDSA (`ed25519-dalek`) and RS256 (computed directly, for Windows Hello). Attestation is "none": which device made a key doesn't matter here. Keys are discoverable, so signing in needs no address typed. Each challenge works once and for five minutes; a signature counter that goes backwards is refused. Email links keep working. Browsers allow passkeys only on a named host over HTTPS (or localhost), so the option is hidden elsewhere.
- **Speculative visits.** Opening a thread marks it read. Reject requests labelled as prefetches with an empty, uncacheable 403 so a speculative load cannot spend that mark or replace a later click. A request without that signal still looks like a normal visit.
- **Mark listed threads as read.** Home submits the last unread delivery sequence shown for each thread. Each sequence identifies the thread and bounds its read mark. Later arrivals stay unread, muted threads are skipped and an older tab cannot undo newer progress.
- **New members start caught up.** `members.joined_seq` makes everything delivered before they joined count as read, so they aren’t greeted by a backlog.
- **A personal hold gives instant mode back its window (December 2026).** Instant delivery took away the time to fix a post before others see it. A member can now hold their own posts for 5, 10 or 30 minutes (Profile → Hold my posts). It reuses the waiting-post machinery: the post is `waiting` with an ETA of `sent_at + hold`, can be edited or withdrawn, and the scheduler delivers it on the first tick after the hold (it runs every 20 s). Replies by email are held the same way. The hold is read at delivery time, so changing it, or turning it off, also applies to posts already waiting. In batch mode it doesn't apply, because the batch already gives that window. A held post can be posted at once by its author ("Post now"). In batch mode only admins can skip the queue, for announcements. Home's "next delivery" line is still about the forum's batches only, because other members' posts aren't held by your setting.
- **Thread notes belong to the thread's starter (December 2026).** Long threads between friends drift, and a newcomer shouldn't have to read 300 posts to learn the dates. A note is optional: a thread has none until its starter writes one, and it stays visible only to them until they choose to show it. That way a note can be drafted, or kept as a private memo, without others seeing it. It is a field on the thread, not a post, so it never takes part in delivery, read marks, digests or search, and editing it notifies no one. A hidden note is the starter's alone: admins don't see it either. Admins can edit or hide a visible note for moderation, but can't reveal, read or start a hidden one. If the starter hides a note while an admin is editing it, the hide wins. A new note starts hidden. When a member leaves and takes their posts, their notes go too. The member export includes the notes on their own threads, even where none of their posts remain. The forum export includes visible notes on delivered threads.
- **Long threads fold what you've read (December 2026).** When at least eight posts you had already read sit between the opening post and your first unread one, they fold into a `<details>` ("Show 16 earlier posts"). The opening post and the three read posts just above the new ones stay in view for context. The folded posts stay in the page, so the whole thread is still one click away, find-in-page and printing still work, and nothing needs JavaScript. That keeps FORUM-UX's rule of showing the whole thread. A fully read thread opens from the beginning unfolded, as before. A link to a folded post opens the fold (a few lines in `app.js`), and keyboard navigation skips posts that aren't drawn.
- **Themes are data, not CSS (December 2026).** Members write themes in a small `key = value` format (`docs/THEMES.md`), and the server turns that into CSS from fixed templates. Raw CSS from members was ruled out. A shared stylesheet could hide or fake parts of the page, load images from elsewhere to see who reads, or fight the layout, and every future change to `app.css` would risk breaking someone's theme. The format covers what people asked for: colours (a light and a dark palette), fonts from system stacks, text size, corners, border width, and a few named styles for buttons, menus, headings, rows and spacing. A theme that leaves text below 4.5:1 contrast is refused, because a shared theme with unreadable text hurts other people too. Faint borders only get a warning. A theme is private until its author shares it. The forum's default (an admin's choice, also used before sign-in) must be a built-in or shared theme. A choice that stops being available, because the theme was unshared or deleted, falls back to the default when the page is drawn. The stored choice isn't rewritten, so sharing the theme again restores it. Paper is the built-in look and links no extra stylesheet. Any other theme is a second same-origin stylesheet at `/theme/<key>-<hash>.css`, so the CSP (`style-src 'self'`) stays as it is. The hash covers the source and the generator version, so the file is cached for good and changes when either changes. A private theme's file is served only to its owner.
- **Away mode trades the email backlog for one summary (December 2026).** A member can be away until a date (Profile → Away), and they're back from the start of that day in the forum's time zone. While away, they get no digests and no follow emails. What arrives meanwhile is never emailed later. Each time away is kept as a row in `away_spans`, and digests and follow emails leave out every post *delivered* inside any of them. A span is dropped only once both the member's cursors, the digest's and the follow emails', have passed its end, so a second absence before the next weekly digest can't let the first one's posts through, and dismissing the summary changes nothing. That holds however the digest and follow runs fall around the return, including a run just after midnight or an early return. Coming back to 200 emails is exactly the inbox feeling the forum avoids. Instead, Home shows "While you were away": posts and threads since they left (others' posts, muted threads left out) and the ten busiest threads, each linked to its first new post. It stays until dismissed, and someone who leaves again before that gets both times in one summary. Read marks are untouched, so everything is still unread and readable as usual. Changing the date while away keeps the original start. They can come back early, and the limit is a year.
- **Every list opens a thread at the reader's place (December 2026).** Opening a thread marks all of it read, so a board title that led to the top of a long thread lost the reader's place for good. Home's lists, the board index and board pages now all lead to the first unread post, through one function (`thread_href`), and to the top only when nothing is unread or the thread is muted. Board pages also say how many posts are new. The "While you were away" list is the exception: it leads to the first post since the member left. Sending a reply, saving, or anything else done in a thread leads back into it, so the same goes there (`back_in`): it opens at your own post, or at the first post that arrived while you wrote. A refused send opens at the reply box all the same. Digests and follow emails open a thread at the first post they brought.
- **A reading round ends where Home was drawn (December 2026).** This is FORUM-UX's "Finish a reading session". Home takes the newest delivery's sequence as the visit's finish line before it builds its list, counts only posts up to it, and its unread titles and latest-post links carry it as `?v=<seq>` before the fragment. The end of a thread opened that way links to the next unread thread whose first unread post is at or before the cutoff, using Home's own list (so muted threads and the member's own posts are left out). When none are left, it says the list is done and, if newer posts have arrived, links back to Home for a new round. It never claims the forum is caught up then. The cutoff lives in the URL, not a cookie, so each tab keeps its own. It is carried through every form and redirect on the thread page (reply, quote, drafts, uploads, edit, withdraw, delete, preferences, errors) without JavaScript. It never grants access, filters the conversation or moves read marks, and a missing, broken or future cutoff simply means live navigation. Cutoffs don't expire, because the age of a visit can't be told from the age of the last delivery.
- **Deploying on merge rolls back the database too (December 2026).** Migrations run when the binary starts, and an older binary may refuse a database a newer one migrated. So the receiver (`deploy/receive.sh`) snapshots the database before each deploy and restores it along with the old binary if the new one doesn't stay healthy for 30 seconds. The cost is losing the writes made in those seconds, which is better than a forum that won't start. The SSH key is pinned to the receiver, and the workflow deploys only CI runs for pushes to the repository's own `main`.
- **A deploy finishes without its sender (December 2026).** Workflows get cancelled and connections drop. The receiver installs only an upload whose checksum matches, and from then on it carries on alone, to a healthy forum or back to the old one. Stopping at the first failed write would leave whatever state it was in.
- **Every deploy waits its turn (December 2026).** Deploys run one at a time, and each one skips itself if main has moved on, so the newest must always get its turn. By default GitHub keeps only the run that was queued last and cancels the others that wait. When several merges come at once that can be an older commit's, and then nothing is deployed. So the job has `queue: max`. Builds may overlap.
- **HSTS from the app, scoped to the forum's own host (December 2026).** Over HTTPS the app sends `Strict-Transport-Security: max-age=31536000`, so it works behind any proxy without proxy configuration. A browser learns it on its first HTTPS visit, so that very first plain-HTTP request is still unprotected (Caddy redirects it). `includeSubDomains` and `preload` are left out: the policy should cover exactly the host the forum runs on, not names under it the operator may use for something else, and preloading is an operator's decision about their whole domain.
- **Closing threads, and a log admins can read (December 2026).** An admin can close a delivered thread to new replies and reopen it (`threads.locked_at`, migration 0004). Replies sent before it closed are still delivered, since their authors had already let go of them. Admins can still reply, to say why. A closed thread refuses new reply drafts, sending a draft, and replies by email, and the writing box comes back with the text and the reason rather than dropping it. Everything an admin does to someone else (deleting a post or all of a member's posts, renaming, moving, closing or reopening a thread, changing a member's status or role) goes into `mod_log`, shown under Admin → Log. The log names the admin and the target, never the deleted text. It is for admins only: with several admins it keeps them accountable to each other, and showing every member suspensions would shame people in a group of friends. Revisit if members ask to see it. Admins editing or hiding a thread note are not logged yet.
- **Following can be automatic, and applies once per thread (December 2026).** A member can follow threads they start, or those and threads they reply in, from their profile. It is off by default: email stays opt-in. The rule runs when a post is sent (web or email), and only the first time it applies to a thread (`auto_follow_done`, migration 0003). Unfollowing a thread or muting it therefore sticks when the member posts there again. An existing mute or follow is never overridden.
- **The classic layout is a member's choice, not a replacement (December 2026).** Issue #3's design (a masthead that scrolls away, no sidebar, unread threads as aligned rows above a fixed board index, tables on board pages, authors in a 72 px column) was at first on trial beside the cards. The maintainer decided to **keep both**, without the reader comparison that had been planned. The price is that every feature is built and tested twice. Each member picks one in their profile (`members.layout`, migration 0002), and the cards stay the default. Both layouts render the same rows in the same order, with the same links, reading round and keyboard hooks. Only the markup and styles differ. Unread marks sit in a fixed gutter so wrapped titles keep one left edge.
- **A theme owns colour, a layout owns structure (December 2026).** The classic layout first had its own muted text, green table heads and row tint, following the device's light or dark setting. A dark theme on a light device then put light titles on light rows, at 1.16:1. Those colours are gone: both layouts take every colour from the theme, and a theme's menu styles reach both menus. Members who want bars or tinted rows choose `headings = bars` and `rows = stripes`. A test keeps colours out of the classic rules.
- **An image chosen without JavaScript is never dropped (December 2026).** The script uploads an image as soon as it's chosen. Without it, the file arrives with whichever button was pressed, and any submit that carries a file adds the image first. A new thread, a reply or a draft then stays a draft, even after Send, and the notice asks the member to check it and send it. Sending straight away would put the image at the end without the member seeing where it landed, and dropping it was the old, silent behaviour. Edits keep the post's state: on a delivered post the image is visible at once, as any saved edit is, and a waiting post stays scheduled for its slot. A named but empty file counts as a broken upload and is refused, keeping the draft. Only an unselected file input (no name, no bytes) counts as no image.
- **Sign-in mail is sent in the background (December 2026).** The page never says whether an address belongs to a member, but a slow or failing mail server used to give it away. The cost is that a member isn't told when sending fails: the page asks them to try again, and the error is in the server log.
- **A new address cancels open links (December 2026).** A member may be changing their address because someone else reads the old mailbox. Sessions stay: “Sign out everywhere” ends those. The addresses for posting by email end too, since the old mailbox holds them; unsubscribe links in old emails go on working.
- **Ending access ends what is still open (December 2026).** “Sign out everywhere”, suspension and removal cancel a member's sign-in and address-change links as well as their sessions, or someone who had borrowed the account could take it over a day later. The current address is told when a change is asked for, not only when it's done, because only then can it still be stopped. Neither email names the new address: the old mailbox may be the reason for the change.
- **A suspended member's waiting posts become drafts (December 2026).** An admin who shuts someone out doesn't expect them to post next week. Drafts rather than deletion, because a suspension can be a mistake. Someone who leaves on their own is different: what they sent before leaving, perhaps a goodbye, goes out as they meant it to.
- **An older page never overwrites newer writing (December 2026).** A reply can be started on one computer and finished on another, so an old page may still hold half of it. Each writing form names the text it was drawn from and the page it is on (`service/writing.rs`). If the stored text has changed since and another page wrote it, nothing is saved: autosave says so, and a button shows both versions. The writer decides; merging two drafts by machine would guess. The script numbers what a page sends, because the last save of a page being closed can overtake the one before it; the late one is dropped. An image added on its own changes no text, so it never makes an old page current. Which page wrote last is only kept in memory. After a restart the text alone decides, and the worst that happens is one question too many.
- **Two clicks on Send are one post (December 2026).** The second click arrives as a request of its own. It comes from the same page with the same text, so it gets the first one's answer. The script also turns the buttons off, but the forum has to work without it.
- **Images arrive while the writing goes on (December 2026).** Adding one used to submit the whole form, and what was typed during the upload was lost. The script now uploads it on its own and puts it where the cursor was. The text holds a stand-in until then, which is never saved. Send waits for images on their way, and stops if one fails: a post shouldn't go out without a picture its writer meant to be in it. Without the script the image still arrives with the form, and is added to the draft as it is stored by then. An image can so be on the server before any stored text shows it. It is hidden from everyone but its owner until then, and deleted by the daily cleanup if a day goes by.
- **Leaving a page saves first, and asks when it can't tell (December 2026).** Links and other buttons on a writing page wait for the draft to be saved, three seconds at most. Closing the tab, Back or a typed address can't wait, so the browser asks whether to leave, though the text is sent at the same moment: it may be refused, and then nobody would be there to read why.
- **An image belongs to its owner's text, wherever that is (December 2026).** It is stored with the post it was added to, but text gets moved to another thread or split in two. So others see an image if any delivered post by its owner shows it, and when its own post goes, the image passes to another of the owner's posts that shows it. A quotation by someone else doesn't count: deleting your post must delete your picture.
- **Image numbers are never used again (December 2026).** Browsers keep an image for a month without asking, so its address must always mean the same image. A counter kept by a trigger gives the numbers. `AUTOINCREMENT` would need the table rebuilt, and that would clear every member's picture.
- **Numbers at the start of lines are shown as typed (December 2026).** Markdown takes a line that starts with "24." for a list item, and numbers the items on from the first. Finnish writes every date and ordinal that way, so "24. joulukuuta" followed by "26. joulukuuta" came out as 24 and 25. The typed numbers now count, unless all in a list are the same, which is how one asks Markdown to do the numbering.
- **Requests are small unless a member's form needs more (December 2026).** A form's body is held in memory while it arrives, and the sign-in and invite forms are open to anyone, so the default limit is 64 KB. A post's preview and the settings page take 2 MB, and the forms with an image 100 MB; those handlers check the session before they read the body. A new route gets the small limit unless it asks for more.
- **A request has to keep arriving (December 2026).** Its body gets 30 seconds, and a second more for every 20 KB that has come, so a large photo gets through on a slow line but a form nobody finishes doesn't hold its connection for ever. Half a minute without a single byte ends it too. The app does this itself, since not everyone runs it behind the same proxy.
- **Stopping takes ten seconds at most (December 2026).** Requests on their way get that long to finish, and then the program exits. Without a limit, one slow download kept the forum closed for everybody at every upgrade.
- **Images up to 65 megapixels (December 2026).** An image is unpacked to at least three bytes a pixel before it's resized, and a small server has a gigabyte of memory in all. Phones' 48 and 64 megapixel photos fit. Larger ones are refused by the size in their header, before any work is done.
- **Quotes and lists nest at most 20 deep (December 2026).** The sanitiser's work grows with the square of the nesting depth, so one post of nothing but `>` could keep the server busy for minutes at every view. Deeper levels are shown at the 20th; the text itself is stored as written.
- **Footnotes are copied into spoilers up to a limit (December 2026).** Every spoiler gets a copy of the post's footnotes and link addresses, so a hundred spoilers and one long note multiply. If the copies add up to more than 100 KB, none are made: the references stay as typed inside the spoilers, and notes only they use stay hidden.
- **CI actions are pinned to commits (December 2026).** The deploy workflow builds the binary that the server runs, so a moved tag in someone else's repository must not change what is built. Renovate proposes the updates.
- **A new passkey is announced by email (December 2026).** Adding one needs only a signed-in browser, so a stolen session could become lasting access. Asking for a fresh sign-in first would add a step to every honest use; an email to the member's address costs nothing and is the same notice an address change sends. It is best effort: a failed send is logged and the passkey stays.
- **A spoiler is taken out before Markdown is parsed (December 2026).** `:::spoiler Title` … `:::` becomes a `<details>` element, which opens without a script. Everything that shows a post's text away from its page (Home, search results, both parts of an email) starts from the text without it (`src/domain/spoiler.rs`), so a new place can't show it by accident. Emails link to the post, because nothing in an email can be opened later. When in doubt it stays hidden: a spoiler nobody closed runs to the end of the post. Footnotes and link addresses that only the spoiler uses move into it, since they're usually written at the end of the post and would give it away. Search still finds the hidden words, but doesn't show them.
- **Mail stops to an address that doesn't work, but sign-in links don't (December 2026).** Amazon SES reports permanent bounces and spam complaints to `/hooks/ses/<secret>`, by way of SNS. Digests, follow emails and invite reminders then skip the address. Links someone has just asked for still go out, since a wrong report must not lock anyone out, and signing in with one clears a bounce. Temporary failures are ignored. The secret in the path is the authorisation, as with unsubscribe links, so there's no signature check and no HTTP client in the binary: an admin confirms the subscription by opening Amazon's link. Reports are kept by address, only for members, so a new address starts afresh. Bounce emails to an IMAP mailbox aren't read: anyone could forge one.
- **A failed email or a restart only delays the emails (December 2026).** Each member has their own place in the follow emails, as in the digest, and it moves once their email has gone out. A follow email that fails is tried again after 5 minutes, then at doubling intervals up to 6 hours. A digest that fails waits for the next one. A digest run counts as done at its end. It remembers whom it has served and which posts it covers. If a restart cuts it short, it goes on from there, so nobody gets a second digest. When the program is told to stop, it begins no more of these emails and waits up to 5 seconds for the ones on their way. If it is killed all the same, one member may get an email twice, which is better than never. The program also remembers in memory whom it has told, because on a full disk the place can't be saved, and the same email would go out every 20 seconds. Invite reminders are the exception: they are marked first, since a reminder is worth less than the annoyance of a second one.
- **The health page says "Unknown" rather than guess (December 2026).** Admin → Health covers the background loop, outgoing and incoming email, disk space and two backup ages (the database and the files, since one can stop while the other goes on). The forum has no keys to its backups, so an hourly root job (`deploy/backup-status.sh`) asks S3 for the newest copies and leaves the times in a file the forum reads. An old report counts as unknown. Litestream only copies changes, so while that file exists the forum writes one mark an hour: otherwise a stopped replica looks like a quiet forum. The page has no figures about members, and it alerts nobody: an outside check on `/healthz` does that, also when the forum is down.
- **Footnotes are rendered by Slowpost, not passed through (December 2026).** A thread page shows many posts, so the renderer's own footnote ids would clash. Slowpost numbers each post's footnotes by first use and scopes their ids to the post (`fn-p12-1`), or to a hash of the text where there is no post, such as a preview. Labels never reach the page, only a footnote's first reference is a link target, and a note that the text can't reach, even through other notes, is left out. The sanitiser accepts an `id` only in exactly that form, so a post still can't name an element. Email gets plain `[1]` markers and a numbered list, since in-page links don't work there.
- **The print view is not a visit (December 2026).** `/t/{id}/print` shows every delivered post, folded ones included, without marking anything read: printing a thread to read later shouldn't take it out of the next digest. It uses the forum's stylesheet without the member's theme, since a dark theme would print dark, and every date shows its year, because paper outlives "this year".
- **One private bookmark, kept apart from read marks (December 2026).** Opening a thread marks it read even if the reader stops halfway; changing that would make unread counts and digests depend on scrolling. Instead each member has one bookmark, set from a post and offered on New. Only one, so it can't grow into a second reading list. It stores just the post: the title is looked up when shown, a deleted post keeps its placeholder as the anchor, and removing the post or thread removes the bookmark. The fold never hides it, and where it coincides with the first unread post only the unread divider is shown.
- **A rough reading estimate on New (December 2026).** New says how long the listed unread posts take to read, so a member can choose between now and later instead of starting and being interrupted. It counts the words of exactly the posts the list covers (not the member's own, not muted threads) at 180 words a minute, a little under the usual English figure because Finnish words are long, and says "less than a minute" below half a minute. It is shown only when there is something to read, and never as a count of anything else.
- **Invite reminders come a day before expiry, without the link (December 2026).** After expiry the only thing an inviter could do is make a new invite; a day before, they can still nudge the person, whose link still works. The link can't go in the email, because only its hash is stored, and storing raw invite tokens to put them in an email would make the database a source of working invites. Each inviter's invites are marked as reminded just before their email is sent, by one update that checks use, revocation, expiry and the inviter's status again at that moment, since an earlier email can take a while. Marking first means a failing mailer costs one reminder rather than an email every scheduler tick. The email names the expiry time instead of saying "a day": right after an upgrade, an invite may have only minutes left.
- **Larger text scales the reading text, not the page (December 2026).** The profile's text size (Normal, Large ×1.15, Larger ×1.3) applies CSS `zoom` to post bodies and the writing box. Every size in the stylesheet is in pixels, so scaling the whole page would be the browser's zoom again, widening columns past the 960 px minimum. Zooming the text box scales everything inside it, code, tables and footnotes included, while the box still fills its column. Navigation, lists and buttons keep their size, since the reading is what tires the eyes. The print view ignores the setting: printing has its own scaling.
- **Admin alter egos: powers only when needed (December 2026).** An admin who also chats with friends shouldn't carry admin powers, or an admin's name, into every post. An ordinary member can be linked to an admin account (`alter_egos`) and switch their session to it from their profile. The session then *is* that account, so posts, drafts, read marks and the log need no second notion of an author. It ends on request or after an hour without use, and every condition (link, role, both accounts active) is checked on each request. Losing any of them also clears the switch from the sessions using it, so getting it back never resumes admin mode without a new, logged switch. An admin can give away only the account they are using, never another admin's name. Switching asks for no fresh sign-in: whoever holds the session could already do everything the member can. Admin mode is lent, so what decides who gets into the account is refused there: its address, a new passkey, invites that make admins, linking others to it, and leaving. Otherwise ending the link wouldn't end the access. Changing another member's role stays possible: it shows on the members page and in the log.
- **An alter ego is secret from members, not from admins (December 2026).** Members see two unrelated accounts. Once a forum has had a link, the members page leaves out who invited whom for everyone, also after the link ends: leaving it out only between the linked accounts would point at them. Admins see links on Admin → Members, and the log records each link and switch, since several people may share one account. The likeliest leak is a tab opened as one account and sent as the other, so forms whose content others can see name the account they were drawn for (`as`) and are refused under another. The writing box gives the text back, still as its author's and without autosave: it goes to the other account only if the writer presses "Continue as …", which names that account. In admin mode the name also stands beside Send, where the band may have scrolled away. Writing style and timing can still give someone away.
- **Admin mode looks like nothing else (December 2026).** It has its own red and white theme, over the account's own choice, and a striped band with the way back. The theme isn't a preset: it can't be chosen, copied, made the default or saved again with the same colours, and its stylesheet is served only to sessions in admin mode. Signing in to an admin account directly is not admin mode and keeps that account's theme.
- **ARM releases are built natively, not cross-compiled (December 2026).** GitHub's ARM runners are free for public repositories, so each archive is built on its own architecture with the same musl toolchain, and the binary is run once (`--version`) before it's packaged. Cross-compiling would need a separate C cross toolchain for SQLite, and a binary that is never run could ship broken. 32-bit ARM isn't built: every Raspberry Pi from the 3 on runs a 64-bit system, and the older ones are too slow to be worth a test. One `SHA256SUMS` lists both archives.
- **A board's starting text is only text (December 2026).** It fills the writing box of a new thread and nothing more: no required fields, no form, and nothing checks that a post follows it, because a template that must be obeyed turns a conversation into paperwork. Replies don't get it, and neither do threads started by email. A post sent with the starting text unchanged is still a post: it's the writer's to judge.
- **The introductions board is only a link (December 2026).** An admin may name one board (the `intro_board` setting, none by default). The confirmation email and the profile page a new member lands on after joining link to a new thread there. Nothing else happens: no automatic post, no announcement to others, and no reminder for someone who doesn't write one, since a newcomer who reads quietly for a while is welcome too. It's a setting, not a board column, because only one board can be it. Deleting that board clears the setting, since SQLite may give its id to the next new board.
- **Reports are quiet and go only to admins (December 2026).** Among friends, a problem with a post otherwise becomes an awkward private message or a public quarrel. "Report" is a plain link under every post but your own, and asks for a reason in a sentence or two, so admins know what to look for. Every admin is emailed except the reporter, the post's author, an admin account the author can switch to, and addresses that bounce, and Admin → Reports lists what's open. The author isn't told. When the author is an admin, the form says they can still see the report on that page, and for everyone else it says what happens if the writer is also an admin, in the same words whoever they are, because a small forum may have only one admin and hiding reports from them would leave nobody to read them. Nothing else is public about a report: no count of reports appears anywhere, so a report can't become a public verdict. Admins mark a report done whatever they decided, because the action itself (deleting, closing, talking to someone) has its own place and log. Ten reports a day per member is plenty for real needs and keeps the admins' mail from being flooded.
- **A scheduled post keeps its own time in both modes (December 2026).** Delivery slots can't stand in for a chosen time: without batches, or after an admin switches modes, a waiting post goes as soon as its hold has passed. So a post sent for later stores `not_before`, and every tick treats it as if it had been sent at `max(sent, not_before − hold)` under the current settings: delivered at once from that time without batches (and not before the author's own hold ends), and with the first batch at or after it in batches. Because this is worked out on each tick, not stored as a delivery time, switching modes before the date can neither release the post early nor strand it. "Post now" and an admin's "Deliver now" still send it at once, since they are the author's own choice. Only the web form can schedule; email replies go as usual. The time is the forum's local time, like the delivery slots, and at most 90 days ahead, which covers a book club's next meeting without filling the queue with forgotten posts.
- **The backups' keys live in AWS Secrets Manager (December 2026).** A backup is worthless if its keys die with the server: restic's password decrypts the images and config, and only the bucket key fetches the database. They used to be copied to "somewhere off the server" by hand, which is easy to skip and was skipped. `deploy/secrets.sh save` puts the four key files and `config.toml` into one secret in the account that already holds the bucket, so there is nothing new to sign up for, and `load` puts them back on a new server, with the mail settings only when asked (`--config`), since a drill must not send mail. It runs on the operator's own `aws login`, not on the server's backup key: a stolen server key can then neither read the secret nor overwrite it with something useless. A password manager still works for anyone not on AWS. We kept restic for the images rather than syncing them to S3 in the clear like the database: the keys being recoverable was the gap, not the encryption.
- **Translations: English keys, one table per language.** Strings stay readable in the source (`t("Save")`), and `src/i18n/fi.rs` maps each to Finnish. No gettext or Fluent: two languages and a few hundred strings don't need plural rules beyond a couple of `1`/`n` branches. A test scans the source for marked strings and fails on any missing translation or placeholder mismatch. The language is a task-local set per request: the member's saved choice, else a visitor's `slowpost_lang` cookie, else the forum's. The header button saves a member's choice, so their emails follow it. Emails take the recipient's language explicitly. Text in the browser script comes from `data-` attributes the server translates; the stylesheet holds no words.

Schema differences from the sketch above:

- `posts.seq`: a counter set at delivery. Read positions (`read_marks.last_read_seq`) and digests track seqs, because post ids follow drafting order and a post drafted early can be delivered late.
- `posts.status` has `deleted`; there is no `withdrawn` (withdrawn posts are drafts again). A partial unique index allows one reply draft per member per thread.
- `members` gains `last_digest_seq`, `joined_seq` and a `removed` status; `invites` gains `role`, `created_at` and `revoked_at`, and `created_by` may be NULL for the command-line invite that makes the first admin.
- `login_tokens` and `sessions` tables (the “can wait until implementation” question): tokens and session ids are stored only as SHA-256 hashes.
- `uploads` records MIME types and dimensions; `threads` records `created_at` and `last_seq`.
- `posts_fts` (FTS5, external content, kept in step by triggers) for search.
- `thread_prefs` (muted or followed, with the seq following started from) and `email_tokens` (reply, new-thread and unsubscribe tokens) for email in and out.
- `passkeys` (COSE public key, algorithm, counter, a name) and `webauthn_challenges`.
- `members.language` (`''` follows the forum's language, set in the admin settings).
- `login_tokens.purpose` tells sign-in, joining and address-change links apart, and `created_at` drives the sign-in rate limit (5 an hour per member, and one more whenever none of them works any longer: the limit is there to spare the mailbox, not to keep its owner out).
- `members.hold_minutes` (0, 5, 10 or 30): how long the member's own posts wait in instant mode.
- `threads.note_md`, `note_visible`, `note_edited_at` and `note_edited_by` hold the optional thread note.
- `members.theme` (`''` follows the forum's default, else a built-in theme's name or `t<id>`) and `themes` (owner, name, source, shared). The forum's default is the `forum_theme` setting.
- `members.away_until`, `away_since` and `away_since_seq` (away mode; the seq stays set until the summary is dismissed).
- `away_spans` (member, started_at, until): each time a member was away, kept until their digest cursor and the follow cursor have both passed it.
- `invites.reminded_at`: when the inviter was told the invite expires soon unused (set before the email goes out).
- `alter_egos` (member, admin account, created, ended) and `sessions.acting_as` and `acting_until`: which admin account a session is using, and until when.
- `members.signature`: plain text under the member's posts, empty for none.
- `mail_failures` (when, the error without addresses): the newest emails the relay refused.
- `undeliverable` (address, why, what the other server said, when): members' addresses that unasked-for mail no longer goes to.
- `members.text_size` (`normal`, `large` or `larger`): the reading text size.
- `boards.template`: Markdown a new thread's writing box starts with, empty for none.
- `reports` (post, reporter, reason, when, resolved when and by whom): posts members told the admins about. One open report per member and post.
- `posts.not_before`: the earliest time a waiting post may be delivered, for posts sent for later. A draft keeps the time chosen for it, so saving or adding an image doesn't lose it; only Send makes it count. Withdrawing a post clears it.
