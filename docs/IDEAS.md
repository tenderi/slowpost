# Ideas for later

**Status: proposals, not plans. December 2026.**

This is a long list of features Slowpost might add someday. Nothing here is
promised, and most of it should probably never be built. The list exists so
that ideas are written down once, argued over once, and judged against
[Slowpost's principles](DESIGN.md#purpose-and-principles) before anyone starts
on code.

## How this list is reviewed

This list was written by Claude and must be reviewed adversarially before it
is merged. **Reviewer (Codex): criticise these ideas as hard as you can.**
For each idea, ask whether it:

- works against slowness, finiteness or calm: does it create a reason to
  check the forum more often, or a feed that never ends?
- adds moderation work, configuration or support burden that a group of about
  ten friends and one volunteer admin would never carry;
- weakens privacy, invites abuse, or creates a new attack surface;
- duplicates something Slowpost already does, or that email or a plain
  conversation between members already does well enough;
- costs more to build and maintain than it is worth to a small forum.

The author answers each objection, either by defending the idea or by changing
or dropping it, until both sides agree. Ideas that lose the argument are
moved to **Rejected**, with the reason, so they are not proposed again. Being
on this list, even after review, is not permission to build anything: each
item still needs its own issue and plan.

Items were checked against the code on 22 December 2026; where Slowpost
already does part of something, the item says so and proposes only the rest.

Each idea gives its reason and its cost. **Size:** S is a day or less, M a few
days, L a week or more, or a new dependency.

## Reading

1. **Private bookmarks.** One bookmark per member, "continue here later", already
   deferred in [the reading changes](DESIGN.md#proposed-reading-changes). It
   handles interruptions without bending read marks. *Size S.*
2. **"Read this later" list.** A short personal list of threads to come back to,
   capped at perhaps ten, so it never grows into a second inbox. *Why not just
   bookmarks:* a list survives several interruptions at once. *Size S.*
3. **Thread summaries written by members.** A long thread's starter or any
   member may write a short "where we are" note at the top. It builds on thread
   notes, which already exist, so this may be only a matter of wording and
   prompting. *Size S.*
4. **Print view.** A clean, single-column page for a whole thread, for people
   who like to read long discussions on paper or save them as PDF. *Size S.*
5. **Annual book.** Once a year, the admin can export the year's threads as one
   EPUB or PDF, a keepsake of the forum's year. *Size M.*
6. **Reading time estimate.** Show "about 12 minutes" on Home for the unread
   posts, so a member can decide whether to read now or later. *Size S.*
7. **"On this day".** On Home, one thread from a year ago, at most once a day.
   It gives old conversations a second life. *Risk:* it is a small nudge to
   visit daily; make it opt-in. *Size S.*

## Writing

8. **Several drafts per thread.** Drafts are already saved on the server, one
   per thread. A member writing two different replies, or a long essay over a
   week, might want named drafts. *Probably unnecessary; listed to be argued.*
   *Size S.*
9. **Scheduled posts.** "Send this on Friday morning": useful for weekly
   threads like a book club. *Size S*, since delivery slots exist already.
10. **Polls.** A simple poll in a thread: choose one or several, results hidden
    until you vote or until the poll closes. Friends use them to pick dates and
    places. *Size M.*
11. **Date-finding poll.** A poll specialised for "when can everyone meet?",
    with a grid of dates. *Why:* it is what small groups organise most often.
    *Size M.*
12. **Footnotes in Markdown.** Long-form writing benefits from them. Tables are
    already on; footnotes are one renderer option away, plus sanitiser rules
    for their links. *Size S.*
13. **Spoiler blocks.** Hidden until clicked, for book, film and game threads.
    Works without JavaScript using `<details>`. *Size S.*
14. **Post templates per board.** A board can offer a starting text, such as
    "Book: / Author: / Thoughts:" for a reading board. *Size S.*
15. **Edit history visible to readers.** Show that a delivered post was edited
    and, on request, what changed. It keeps edits honest. *Size M.*
16. **Audio and file attachments.** PDFs, short audio clips. *Risk:* storage
    and abuse; keep strict size limits and a type allow-list. *Size M.*

## Conversation shape

17. **Letters.** Private, slow, one-to-one messages that are delivered like
    posts, with the same hold time. It is the forum's spirit applied to direct
    messages, which Slowpost has none of today. *Risk:* private messages bring
    harassment with no witnesses; needs blocking and a report path. *Size L.*
18. **Pen-pal pairing.** Opt-in: once a month, pair two members who rarely talk
    for a letter exchange. Depends on letters. *Size M.*
19. **Long-form "essays" board type.** One post per member per week, replies
    only after a day has passed, so responses are considered. *Size M.*
20. **Thread pacing.** The starter can set "at most one reply per member per
    day" in one thread. Generalises the existing per-thread cap. *Size S.*
21. **Closing a thread with a conclusion.** Admins can already lock a
    thread. The starter could mark their own thread done with a closing line,
    shown at the top, so a finished conversation reads as finished, not
    abandoned. *Size S.*
22. **Reactions as short notes, not counts.** Instead of likes, a one-line
    "thanks" that the author sees privately. No numbers anywhere. *Size M.*

## Members

23. **"How I know people here".** The members page and bios exist. A member
    could add one line to another member's entry that only they see ("Anna:
    Pekka's sister, met at the 2019 sauna trip"), for forums where not
    everyone knows everyone. *Size S.*
24. **Gentle introductions.** A new member's first post goes to an
    introductions board, and members are told once. *Size S.*
25. **Birthdays.** Optional; shown on Home on the day. *Size S.*
26. **Member-to-member blocking.** Hide a member's posts from yourself. Even
    among friends, it avoids forcing the admin into a quarrel. *Size S.*
27. **Away mode visible to others.** "Anna is away until 3 January" next to her
    name, so nobody waits for her reply. Builds on away mode. *Size S.*
28. **Display name history.** A member who renames is still recognisable:
    show "formerly X" for a while. *Size S.*

## Email

29. **Per-board email settings.** Digest some boards, get every post for
    others, nothing for the rest. *Size M.*
30. **Monthly digest.** For members who visit rarely. *Size S.*
31. **Plain-text-only email option.** Some people prefer it. *Size S.*
32. **Reply-by-email for letters and polls.** Reply by email already works
    for posts; extend it to whatever new kinds of message this list adds, so
    phone users are never left out. *Size S per kind.*
33. **Bounce handling.** SES reports bounces and complaints; stop mailing an
    address that bounces and tell the admin. *Size M.*

## Admin and moderation

34. **Moderation log visible to all members.** The log exists but only
    admins read it. Showing it to everyone (never the deleted text) suits a
    group of friends. *Size S.*
35. **Board-level moderators.** A member trusted with one board. *Risk:* adds
    roles to a forum that has two; only worth it past ~30 members. *Size M.*
36. **Report a post.** A quiet button that tells the admin, with a reason.
    *Size S.*
37. **Invite with a personal note.** The invite email carries the inviter's
    own words. *Size S.*
38. **Invite expiry reminders.** Tell the inviter when their invite was never
    used. *Size S.*
39. **Admin health page.** Last backup, last delivery tick, mail failures,
    disk use, in one page. Some of this exists in the CLI status. *Size S.*
40. **Custom emoji or forum-specific stickers.** *Risk:* drifts toward chat.
    *Size M.*

## Operating

41. **Built-in backup status.** Litestream and restic run beside Slowpost;
    Slowpost could read their state and warn the admin when a backup is old.
    *Size M.*
42. **One-command upgrade.** `slowpost upgrade` downloads the release, checks
    its signature, keeps the previous binary and restarts. *Size M.*
43. **Signed releases.** Publish checksums and a signature with each release.
    *Size S.*
44. **ARM build.** For Raspberry Pi and ARM servers. *Size S* in CI.
45. **Postgres support.** *Risk:* doubles the testing surface for no benefit
    to a ten-person forum. Listed so it can be rejected. *Size L.*
46. **Federation between Slowpost instances.** Two small forums sharing one
    board. *Risk:* enormous complexity, privacy questions. *Size L.*

## Access

47. **Keyboard shortcuts for writing tools.** Reading shortcuts exist (`j`,
    `k`, `g`, `?`). Writing has only send and save. Shortcuts for quote,
    link and image would finish the set. *Size S.*
48. **Screen reader review.** Audit the pages with a screen reader and fix
    what is found. *Size M.*
49. **Larger text setting.** A per-member text size, beyond the browser's
    zoom, that keeps the layout's columns. *Size S.*
50. **Read-only phone view.** Not a phone layout, which is rejected, but a
    simple single-column reading page for one thread, linked from emails.
    *Risk:* contradicts the desktop-only decision; needs a strong case.
    *Size M.*

## Rejected

Nothing yet. Ideas that lose the review move here, each with the reason.
