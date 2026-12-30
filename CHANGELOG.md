# Changelog

Slowpost follows [semantic versioning](https://semver.org/). Upgrading runs any new database migrations when the server starts; migrations are only ever added, never changed.

## Unreleased

### Added

- `deploy/secrets.sh` keeps the backups' keys (restic's password, the bucket keys, `litestream.yml`) and the mail settings (`config.toml`, and `/etc/slowpost/env` if passwords are kept there) in AWS Secrets Manager, as one secret. `save` runs on the server; `load` puts them back on a new one, and `load --config` brings the mail settings too, for a failover. Without restic's password the image backups can't be decrypted, so operators should run `save` once on their server (see "Keep the keys off the server" in `docs/DEPLOYMENT.md`).

### Security

- The button on the sign-in link page can only sign in. Upgrading is recommended.
- "Sign out everywhere" also cancels open sign-in and address-change links, and so does suspending or removing a member.
- Asking for a new email address now also tells the current address, while the change can still be stopped. The notice sent once the address has changed no longer names the new one. A change also ends the private addresses for posting by email that were sent to the old mailbox.
- Admin mode can no longer change who gets into the admin account: its email address, new passkeys, invites that make admins, linking other members to it, and leaving the forum. Sign in to the account itself for those.
- The invite page shows admins the open invites that make admins and somebody else made, and the admin log says when one is made.
- The page a sign-in link opens says whose account it is for.
- Asking for an email address that belongs to another member, or joining with one, no longer says so. The member who has it gets an email instead.
- Trying to do something to a post nobody has seen yet gives the same answer whether there is one or not.
- An admin who becomes an ordinary member loses their open invites that make admins. Their other invites still work.

### Changed

- Someone who left can come back with a new invite, used with the same address: they get their old account back. If an admin removed them, or they left before this version, an admin has to let them back in. Admin → Members shows who left and who was removed, and Remove stops an invite from bringing back someone who left. Adds migration 0020.
- Two members can't have the same name, nor can anyone take the name of a member who has left. Members who share a name now keep it until they change it.
- Pages stay quick when a forum has very many posts, and large pictures use less memory on the server.
- A single letter in a search finds only that letter as a word, not every word that begins with it.
- When an admin suspends or removes a member, posts the member had waiting for delivery go back to being drafts instead of being delivered. Someone who leaves on their own still has their waiting posts delivered, unless they delete all their posts.
- Deploy on merge: the workflow builds in one job and sends from another, so the code that runs during a build never has the key to the server. `deploy/send.sh` sends the binary's SHA-256 along, and `deploy/receive.sh` refuses an upload that doesn't match it. Install the new receiver on your server after upgrading: `install -D -m 755 deploy/receive.sh /usr/local/lib/slowpost/receive`.
- Images are added while you go on writing. Choosing, dropping or pasting one no longer reloads the page, several can be added at once, and each lands where the cursor was. If one can't be added, the page says so, and Send waits until you've seen it.
- The draft is saved at least every ten seconds while you type, not only when you pause, and also when you follow a link. The browser asks before you leave a page with text that isn't saved yet, also where nothing saves by itself (editing a sent post, a thread note, the profile).
- Images that their post doesn't show are deleted once a day, instead of only when the post is sent. An image added in the last day is kept, since someone may still be writing the text around it, but only its owner can open it. An image taken out of a sent post is still deleted at once.
- On a forum with alter egos, the members page no longer says who invited whom. Admins have the invite tree.
- A report about a post isn't emailed to the admin account its author can switch to, and the form says what a writer who is also an admin can see.
- Images can have up to 65 megapixels. Larger ones, such as a phone's 108 or 200 megapixel photos, are refused with a message, because working on them could take more memory than a small server has.
- `deploy/slowpost.service` sets `TimeoutStopSec=20` and `LimitNOFILE=8192`. Upgrades don't change an installed unit: copy the new one to `/etc/systemd/system/`, run `systemctl daemon-reload` and restart Slowpost. Adds migration 0015, an index.

### Fixed

- A deleted post no longer counts as new on its thread's page, and a board's page no longer names its writer as the last to post.
- The unread count at the top of a thread's page no longer includes the thread itself.
- The command line refuses what it doesn't know. A mistyped `invite --admin` made an invite for an ordinary member. `--config=file` works too.
- `check-config` also finds a sender address that isn't one, and says where replies by email go. A `base_url` with a folder in it is refused: links in emails couldn't work.
- For operators: the guide no longer says that a server someone has taken over can't destroy its backups. It says how long you have to notice, now 90 days, and how to bring them back. Run the lifecycle command in `docs/DEPLOYMENT.md` again to get the longer time.
- A page left open somewhere no longer overwrites newer writing. If a draft or post was changed, sent or discarded on another page, nothing is saved, and the writing page shows both versions to choose from.
- Text typed while an image uploaded was lost.
- Someone who goes away again before dismissing "While you were away" gets both times in one summary. The first one used to disappear.
- Home and the unsubscribe page say which emails stop. Invite reminders still come.
- After you send a reply, save or do something else in a thread, it opens at the first post others wrote in the meantime, if there is one. It used to open at your own post, below theirs, and theirs were marked as read.
- After a batch, a board lists its threads by their newest post, as the board index does.
- A wide table scrolls by itself, and a long word in a title breaks, instead of the whole page scrolling sideways.
- A picture inside a link opens the link. Excerpts and reading times keep the words of lists and tables apart.
- Quote is no longer offered where nobody can reply. The invite page says when posts are delivered only on a forum that does so in batches.
- The print view is light on a dark device too. An address with a mistake in it gives the forum's own page in the reader's language.
- Clicking Send twice could post twice.
- Two things done to one post at the same moment, such as deleting it while its author saves it, could leave it half done: a deleted post with text, or a sent one gone. One of the two now happens, and the other is refused.
- What you do is finished even if the connection breaks half-way. An image could be left on the server without a post, or a thread without its post.
- Uploading a profile picture twice at once left one of them on the server for good. Such leftovers are now deleted with the unused images.
- An action could fail with an error page while a command such as `slowpost invite` was writing to the database. It now waits for its turn.
- When the disk is full, posting gives an error page and a line in the log. It used to say "There's nothing here."
- Digests start from the moment they're turned on, and so do those of a member who is let back in. The first one used to hold everything unread since they stopped, up to 200 posts a day.
- With batches, Home named the wrong delivery in the half hour before one, and counted posts scheduled for later days among those waiting for it.
- Enter in the "Send later" field, or in the title in a browser without JavaScript, saves the draft or the changes. It used to ask for an image.
- Changing the language on the page of a refused reply gave an empty page.
- The columns of a table keep the alignment they're given.
- An image in an excerpt or a digest is called "kuva" in Finnish, and Finnish has its singulars ("1 lukematon ketju").
- A board that looks empty but can't be deleted says why: someone has started a thread on it that isn't out yet.
- A theme must keep links readable on notes and error messages too. Themes saved before this stay in use, and can be renamed or no longer shared as they are.
- After signing out, the browser's Back button no longer shows the pages you had open.
- Letters pasted as two characters, which happens with ä and ö from a Mac or a PDF, are saved as one, so that searches find them.
- The limit of posts per thread per day counts a post on the day it's meant for. Posts sent for later got around it. One that is posted at once after all counts on that day.
- If a background job crashes, its next round runs all the same. It used to stop until a restart.
- A link from an email or another site can't show its own text in the forum's message box.
- Over HTTPS, the session cookie has a name that other sites on the same domain can't use (`__Host-slowpost_session`). Everyone stays signed in.
- Links in digests and follow emails open a thread at the first post in the email, not at its top.
- Digests and follow emails no longer offer replies to a closed thread. They show which tasks in a list are done, and links in their text part have full addresses.
- "Draft saved" was shown for a post that had already been sent, though nothing was saved.
- After five sign-in links in an hour, a member had to wait out the hour even when none of the links worked any longer. A new one now comes as soon as the others have expired or been used.
- A thread could be published under the title "Untitled draft". It now asks for a title.
- Many messages were in English on Finnish pages: most of those with a number or a name in them ("That file is over the 10 MB limit."), and the checks on titles, names, image formats and settings.
- A spoiler is hidden wherever it stands: also in a numbered or nested list, on the same line as a list's dash, and right after a line of HTML. It used to work only near the start of a line.
- A footnote written inside another one could end the spoiler or quotation around it too early.
- A quotation holds all of the quoted text, also when its lines end in an unusual way.
- Names and titles can't be invisible. Characters that nobody sees or that turn the text after them around are left out, but for the ones that emoji and some scripts need.
- An email address that mail would go somewhere else than it says is refused.
- In the text part of emails, posts are set in, so that a line of one can't look like the start of the next. The forum export's `members.csv` can't hold a formula, and its README says that posts are as typed.
- Exports show images that have a title or an address written further down, too.
- A browser that is used stays signed in. It used to be signed out 90 days after signing in, however often it was used.
- A footnote in a reply was mixed up with one in the post it quotes when both had the same label, such as `[^1]`. Quoted footnotes now get labels of their own.
- Copied spreadsheet cells were pasted as a picture of them instead of as text.
- When the settings, a board or your profile can't be saved, the form comes back as you typed it. Moving a board up or down also saves what was typed in its form.
- Times can be typed the Finnish way (`7.00`), and a "send later" date must have a year between 2000 and 9998.
- An old settings page can no longer choose a deleted board as the introductions board.
- A post withdrawn at the moment it was delivered could be a draft again and still show in the thread. It now stays delivered, and the page says so.
- Two admins suspending, demoting or removing each other at the same moment, or leaving together, could leave the forum without an admin.
- The only active admin couldn't demote or remove another admin who was already suspended.
- Deploy on merge: when the connection to the server was lost during a deploy, the receiver could stop half-way, with part of a binary installed or without rolling back a bad one. It now refuses an incomplete upload and finishes what it began.
- Deploy on merge: when several merges came within a minute or so, the newest could be left undeployed until the next one.
- Restarting or upgrading waited for the slowest download to finish. It now takes ten seconds at most.
- Searching thread titles told Ä and ä, and Ö and ö, apart, so "öljy" didn't find "Öljy". It also needed the words in the same order as in the title.
- A request that stops arriving is ended after half a minute, and one slow page no longer holds up the others on a server with one processor.
- A Finnish date or ordinal at the start of a line keeps its number. "24. joulukuuta" and "26. joulukuuta" on lines of their own are a numbered list in Markdown, and were shown as 24 and 25; excerpts left the numbers out.
- Posts with very many footnotes, or many spoilers that share long ones, take far less time and memory to show.
- A mail server that stopped answering in the middle of an email could hold up deliveries and all later mail. Slowpost now gives up on it after a minute.
- Images kept at full quality could keep some metadata: what phones add after the end of a photo, and kinds of data Slowpost didn't know. Now only the picture, its colours and its orientation are kept. Images stored earlier are cleaned once, soon after the upgrade.
- A PNG photo taken upright and kept at full quality opened on its side.
- An export that was cancelled before it was ready left its file on the server until someone removed it.
- A new image could get the number of one that was deleted. Browsers that had seen the deleted image then showed it in place of the new one, and an old quotation of it showed the new one. Numbers are now never used again. Adds migration 0016.
- An image whose text was moved to another post, for example from a draft in the wrong thread, was missing for everyone but its owner, and was deleted with the first post.
- The forum export has only the images that members can see: those that a delivered post shows, and profile pictures.
- Follow emails are no longer lost when the mail server refuses one or the server restarts. They go out later. A digest cut short by a restart goes on where it was, and a weekly digest missed on a Monday comes with the next day's.
- A slow mail server no longer delays posts that are due.
- A sign-in link asked for just before a restart is still sent.

## 0.4.0 (2026-12-24)

### Added

- Releases include a build for 64-bit ARM servers, such as a Raspberry Pi 3 or newer on a 64-bit system, or an ARM cloud server: `slowpost-aarch64-linux.tar.gz`. `SHA256SUMS` lists both archives, so check a download with `sha256sum -c --ignore-missing SHA256SUMS`.
- A board can have a starting text for new threads, such as "Book: / Author: / Thoughts:" on a reading board. An admin sets it under Admin → Boards; the writing box of a new thread in that board starts with it, and the writer can change or delete it. Adds migration 0012.
- An introductions board: in Admin → Settings, an admin can choose a board where new members are invited to say hello. The confirmation email and the first page after joining then link to a new thread there. Nothing is posted or announced for anyone; it's only a link.
- Report a post: "Report" under any post but your own asks for a sentence on what's wrong and sends it to the admins by email. Only admins see reports and who sent them; the post's author isn't told or emailed (if they're an admin, the form says they can still see it on the admin page). Admins find open reports under Admin → Reports and mark each done. A member can send up to ten reports a day. Adds migration 0013.
- Send later: under the writing box, "Send later" takes a date and time up to 90 days ahead, for a thread or a reply. The post waits until then, and you can still edit or withdraw it. Without batches it appears at that time; with batches, in the first delivery at or after it. Switching between the two before then doesn't change when it appears. Adds migration 0014.

### Fixed

- In the cards layout, a count in the top bar (new posts beside Home) no longer drops below its word when the bar is crowded, as it was for admins in Finnish.

## 0.3.0 (2026-12-24)

### Added

- Admin → Health shows how the forum's machinery is doing: background work, email in and out, disk space, and how old the newest backups are. What can't be checked says "Unknown". To see the backups' age, set up the small hourly job in the deployment guide. Adds migration 0011.
- Spoilers in posts: write `:::spoiler The ending` on a line of its own, then the text, then `:::`. Readers see "Spoiler: The ending" and open it if they want to. The hidden text stays out of Home, search results and emails, which link to the post instead, and a quotation of it is a spoiler too. (`:::spoileri` works as well.)
- When email to a member comes back for good, or they mark it as spam, the forum stops sending them digests, follow emails and reminders. Admins get an email and see it under Admin → Members. The member sees a note on every page, where they can start the emails again or change their address. Sign-in links still go out. It needs Amazon SES and a few steps in the deployment guide. Adds migration 0010.
- Signatures: up to three lines of plain text under your posts, set in your profile. Changing it changes it under earlier posts too, and it stays out of quotes and emails. Adds migration 0009.
- Threads show how many posts each author has written, and the author's name leads to the members page.
- Admin powers only when needed: an admin can let an ordinary member act as their admin account. The member switches to it from the profile and back; meanwhile the pages turn red and white and posts carry the admin account's name. Only admins can see who is behind it, and every switch is in the admin log. Adds migration 0008.
- A text size in the profile: Normal, Large or Larger. It makes posts, thread notes, the writing box and its preview bigger, code and footnotes included, while the columns keep their widths, which the browser's zoom doesn't.
- A day before an unused invite expires, the member who made it gets one email saying so, so they can nudge the person while the link still works or make a new invite. Several invites lapsing together make one email. Invites made on the command line aren't reminded.
- Releases carry a `SHA256SUMS` file and a signed build attestation, so operators can check that an archive is intact and was built by the project's release workflow (`gh attestation verify`). The deployment guide shows how.
- Ctrl+K while writing makes a link, from the selected text or around a selected address. The `?` dialog lists it, and says that pasting or dropping an image into the text box adds it.
- Footnotes in posts: write `[^1]` in the text and `[^1]: The note.` on its own line. They are numbered in order and gathered under the post, with links both ways; emails show them as a numbered list.
- New says roughly how long the unread posts take to read ("About 3 minutes of reading."), so you can decide whether to read now or later.
- A print view for every thread ("Print view" under the title): the whole conversation in one column, with full dates and no buttons, for paper or a PDF. Opening it doesn't mark anything read.
- A private bookmark. "Bookmark here" under any post marks where you stopped; New then offers "Continue from your bookmark", and the thread shows "You stopped here" at that post. Each member has one, and moving it replaces the old one. It doesn't change what counts as read or what goes into your emails. Adds migration 0005.

### Changed

- The two layouts show the same things. The classic Home can mark the listed threads as read and says who wrote the new posts; cards say when a thread was started and who wrote last.
- When you're caught up, Home names the next delivery once.
- The classic layout gives writing the whole window, and a theme's density works in all of it.
- Boards and threads show the way back above and below: Home › Boards › the board. A thread you can answer has "Write a reply" under its title, which jumps to the writing box.
- The front page is called Home everywhere (it was New in the cards layout), and boards are "Keskustelualueet" in Finnish.
- The classic layout takes every colour from your theme. Its own green table headings and tinted rows are gone; `headings = bars` and `rows = stripes` in a theme bring them back in that theme's colours. With a dark theme on a light device, or the reverse, titles on every other row were unreadable. A theme's menu style now works in the classic layout too.
- A thread opened from a board page starts at the first post you haven't read, as it does from New, and the board says how many posts are new.
- Quoting no longer reloads the page, so writing that wasn't saved yet stays in the box. If the quote can't be fetched, a message beside the post offers to try again. A quote of selected text holds only the part from that post. New quotes are introduced in the forum's language ("Anna kirjoitti:").

### Fixed

- In the classic layout on a wide window, the line about the next delivery lines up with the rest of the masthead.
- Enter follows the keyboard focus. After choosing a row with `j` and then moving to a link with Tab, Enter opened the row's thread, and marked it read, instead of the link. Moving the focus now clears the chosen row, and `j` and `k` go on from the focused control.

## 0.2.0 (2026-12-22)

A security release: fixes from a review of the code, the deployment and the server. Upgrading is a binary swap, with no new migrations. To get the tighter systemd sandbox, also install the new unit, as the systemd item below explains.

### Security

- Adding a passkey sends the member an email naming it, with how to remove it. Someone who got hold of a signed-in browser could otherwise add their own passkey and keep access after being signed out.
- Asking for a sign-in link takes the same time and shows the same page whether or not the address belongs to a member, even when the mail server is slow or down. A failure to send is in the server log.
- Changing your email address cancels every sign-in and address-change link you had open, so a link sent to the old mailbox no longer works.
- An invite link sends at most 5 confirmation emails an hour, and so does a member changing their address.
- Visitors who aren't signed in can no longer use up the server's memory by sending very large forms. Only signed-in members can send large requests, and only where a form takes a long text or an image.
- A post made of thousands of nested quotes or lists no longer keeps the server busy for minutes each time someone opens it. Quotes and lists nested more than 20 deep are shown at the 20th level.
- Passkeys with an oversized RSA exponent are refused.
- The systemd unit filters system calls and hides other processes, and the files Slowpost writes are readable only by its own user and group. Upgrading the binary doesn't change the unit: run `deploy/install.sh` again, or copy `deploy/slowpost.service` to `/etc/systemd/system/`, then `systemctl daemon-reload && systemctl restart slowpost`.
- The deployment guide recommends Caddy's own package repository on Ubuntu, whose packaged Caddy is years old.

## 0.1.0 (2026-12-21)

The first release.

### Reading

- Boards, threads and posts, in time order. Home shows what is new since your last visit, then says you're all caught up. A reading round leads from one unread thread to the next until the list you started with is done.
- Long threads fold the posts you have already read.
- Two layouts, chosen by each member: cards with the boards in a sidebar, or a classic forum with tables of threads and authors beside their posts.
- Search over every delivered post and thread title, narrowed to a board or a member and sorted by best match or newest first. With no words, it lists everything someone wrote.
- Mute a thread, or follow it to be emailed after each delivery.
- Keyboard shortcuts for reading and writing (`?` lists them).
- Themes: built-in presets and member-written themes in a small text format, which can be shared with the forum.
- Finnish and English, with Finnish as the default.

### Writing

- Markdown with a side-by-side preview, quoting and drafts that save themselves.
- Images are resized and stripped of location and other metadata, or kept at full quality per image. An image chosen without JavaScript is kept, not dropped.
- Posts are delivered at once by default. An admin can switch to batches at fixed times of day; until its batch goes out, a post can still be edited or withdrawn. Without batches, each member can hold their own posts for 5, 10 or 30 minutes to get the same window.
- Thread notes: the starter can pin a short "where we are" note and choose who sees it.
- Reply to a post, or start a thread, by email.

### Email

- Sign in with an emailed link or a passkey; there are no passwords.
- A daily or weekly digest of unread posts, and an email after each delivery in threads you follow. Threads you start, or also those you reply in, can be followed for you.
- Away mode pauses all of it until a date and sums up what happened on Home when you're back. Digests and follow emails have one-click unsubscribe.

### Members and admins

- Invite-only, with invite links, optional quotas and the tree of who invited whom.
- Members can export their posts as Markdown, change their address, sign out everywhere, and leave, optionally taking their posts with them.
- Admins manage boards and settings.
- Admins can suspend or remove members, change their role, delete other members' posts, and rename, move or close threads. These actions are written to a log that admins can read; changes to boards and settings are not.
- Admins can export the whole forum and delete unused images.

### Running it

- One static binary, one SQLite file and one config file. `deploy/install.sh` installs it as a systemd service, and the [deployment guide](docs/DEPLOYMENT.md) covers HTTPS with Caddy.
- Continuous backups with Litestream and nightly restic snapshots to S3. `deploy/restore.sh` runs a restore drill, or fails over to a new server. The scripts are tested with stand-ins for these tools, but a restore from a real bucket has not been tried yet: run a drill before you rely on it.
- Optional deploy on merge, which snapshots the database and rolls back both the binary and the database if the new version isn't healthy within 30 seconds.
- Security headers (a content security policy, and HSTS over HTTPS), cross-origin protection for forms, and a rate limit on sign-in emails.
