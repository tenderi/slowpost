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

Items were checked against the code on 22 December 2026, and again in
review; where Slowpost
already does part of something, the item says so and proposes only the rest.

Each idea gives its reason and its cost. **Size:** S is a day or less, M a few
days, L a week or more, or a new dependency.

## Reading

- **1. Private bookmarks.** One bookmark per member, "continue here later".
  It handles interruptions without bending read marks. *Built (December
  2026).*
- **4. Print view.** A clean, single-column page for a whole thread, for
  people who like to read long discussions on paper or save them as PDF.
  *Built (December 2026).*
- **5. Annual book.** A keepsake of the forum's year as EPUB or PDF.
  *Changed in review:* first make one by hand from the admin's Markdown
  export, filtered to the year and typeset outside Slowpost. The export also
  holds member data that must not travel with a keepsake, so check that the
  book contains only the intended posts and images, including a thread that
  spans New Year. Build it into Slowpost only if that trial shows a gap.
  *Size: none, then M.*
- **6. Reading time estimate.** Show "about 12 minutes" on Home for the
  unread posts, so a member can decide whether to read now or later.
  *Built (December 2026).*
- **7. "A year ago" in the weekly digest.** One thread from a year earlier, as
  the last item of the weekly digest email, never on Home. *Changed in
  review:* on Home it would give readers another task after "caught up".
  It is only appended to a digest that is going out anyway: a caught-up
  reader, who gets no digest, gets no email for it either, and a muted
  thread is never chosen. Opt-in. *Size S.*

## Writing

- **9. Scheduled posts.** "Send this on Friday morning": useful for weekly
  threads like a book club. *Changed in review:* it needs its own earliest
  delivery time, honoured in both modes. Delivery slots don't provide it:
  in instant mode, or after an admin switches modes, a waiting post goes out
  as soon as the author's personal hold has passed: on the next tick with
  zero hold, or 25 minutes later for a switch five minutes into a 30-minute
  hold. Tests: switch modes before the date; a time that falls
  between two batch slots. *Size M.*
- **11. Finding a date.** Small groups organise meetings more than anything
  else. *Changed in review:* first try it with no code: the starter lists
  dates in a thread, people answer, and the thread note records the agreed
  date. Build a date grid only if a real group struggles to reconcile the
  replies, and then keep it open long enough for members who read by
  digest. *Size: none, then M.*
- **12. Footnotes in Markdown.** Long-form writing benefits from them.
  *Built (December 2026),* with ids unique per post and plain markers in
  email.
- **13. Spoiler blocks.** Hidden until clicked, for book, film and game threads.
  *Changed in review:* raw HTML is shown as text, so it needs its own
  Markdown syntax, rendered as `<details>` on the web (no JavaScript). Email
  is the hard part: the digest's text part carries the raw Markdown, so
  every email must replace the hidden passage with a labelled link to the
  post. Test that the passage is in neither part of digest or follow mail.
  *Size M.*
- **14. Post templates per board.** A board can offer a starting text, such as
  "Book: / Author: / Thoughts:" for a reading board. *Size S.*
## Conversation shape

- **19. Long-form "essays" board type.** One post per member per week, replies
  only after a day has passed, so responses are considered. *Size M.*
- **20. Thread pacing.** The starter can set "at most one reply per member per
  day" in one thread. Generalises the existing per-thread cap. *Size S.*
- **21. Closing a thread with a conclusion.** *Changed in review:* first, try
  the existing thread note as the conclusion (the starter writes "Decided:
  …" at the top); it needs no code. Build a "concluded" marker only if
  members still can't tell finished threads from abandoned ones. Closing to
  replies stays an admin action. *Size: none, then S.*
## Members

- **23. "How I know people here".** The members page and bios exist. A member
  could add one line to another member's entry that only they see ("Anna:
  Pekka's sister, met at the 2019 sauna trip"), for forums where not
  everyone knows everyone. *Size S.*
- **24. An invitation to introduce yourself.** The welcome page and first
  email suggest the introductions board with an ordinary link. *Changed in
  review:* nothing is routed or announced automatically, because a first
  post may be an email reply that belongs in its own thread. *Size S.*
- **25. Birthdays.** Optional, entered by the member, shown only on their
  profile. *Changed in review:* no "today is Anna's birthday" on Home,
  since a day-only prompt is a reason to visit daily. *Size S.*
- **26. Member-to-member blocking.** Hide a member's posts from yourself. Even
  among friends, it avoids forcing the admin into a quarrel. *Size S.*
## Email

- **29. Per-board email settings.** Digest some boards, get every post for
  others, nothing for the rest. *Size M.*
- **30. Monthly digest.** For members who visit rarely. *Size S.*
- **31. Plain-text-only email option.** Some people prefer it. *Size S.*
- **33. Bounce handling.** SES reports bounces and complaints; stop mailing an
  address that bounces and tell the admin. *Built (December 2026).*

## Admin and moderation

- **35. Board-level moderators.** A member trusted with one board. *Risk:* adds
  roles to a forum that has two; only worth it past ~30 members. *Size M.*
- **36. Report a post.** A quiet button that tells the admin, with a reason.
  *Size S.*
- **38. Invite expiry reminders.** Tell the inviter when their invite was never
  used. *Size S.* *Built (December 2026)*, a day before expiry rather than
  after it, while the person can still use the link.
## Operating

- **41. Admin health page, with backup status.** One admin page: last
  delivery tick, recent mail failures, disk use and backup age. *Changed in
  review (merged with the old #39):* the binary has no status command
  today. It shows two ages, the database
  replica and the file backup (uploads and config), because one can be
  current while the other is stale. Each says "unknown" when Slowpost can't
  see its tool, never "fine", and "recent" only for a backup it has
  verified, such as Litestream's latest replica time. *Size M.*
- **42. One-command upgrade.** `slowpost upgrade` downloads a release,
  verifies it (#43), and installs it. *Changed in review:* keeping the old
  binary is not enough, because startup migrates the schema and the old
  binary may not read it. It must work like the deploy receiver in
  `deploy/receive.sh`: snapshot the database first, and on a failed start
  restore the snapshot and the old binary together. Test a migration that
  succeeds followed by a start that fails. *Size M.*
- **43. Signed releases.** Publish checksums and a signature with each
  release. *Built (December 2026)* as `SHA256SUMS` and a GitHub build
  attestation.
- **44. ARM build.** For Raspberry Pi and ARM servers. *Size S* in CI.
## Access

- **47. Shortcuts for links and images in the editor.** Ctrl+K for links.
  *Built (December 2026).* No key for images: in review, every free-looking
  combination turned out to belong to a browser or a password manager
  (Ctrl+Shift+L is Bitwarden's autofill), and pasting or dropping an image
  already works, so the help says so instead.
- **48. Screen reader review.** Audit the pages with a screen reader and fix
  what is found. *Size M.*
- **49. Larger text setting.** A per-member text size, beyond the browser's
  zoom, that keeps the layout's columns. *Size S.* *Built (December 2026)*
  for the reading text: posts, notes and the writing box.
## Rejected

Ideas that lost the review, each with the reason. Numbers are kept so the
review discussion still reads.

- **2. "Read this later" list.** A second queue gives readers another task
  after "caught up". The single bookmark (#1) covers interruptions.
- **3. Thread summaries by any member.** The starter's thread note already
  does this. Letting other members write it changes who owns it, and saving
  replaces one field, so a second writer could erase a hidden note.
- **8. Several named drafts per thread.** A week-long essay already
  survives in the one saved draft. Two drafts would break the one-draft rule
  that saving and withdrawing rely on, and withdrawing could append private
  text to the wrong draft.
- **10. Polls.** Voting to see the results rewards a throwaway vote, and
  live totals give people a reason to refresh. Date-finding (#11) is the
  real need.
- **15. Edit history visible to readers.** Edits after the grace period are
  already marked. Showing the old text would let a later reader recover
  personal information the author removed.
- **16. Audio and file attachments.** PDFs and audio carry names and tags
  that a size limit doesn't remove, unlike images, whose metadata Slowpost
  strips. Revisit for a specific need, with metadata removal, authenticated
  downloads and cleanup tested per format.
- **17. Letters (private messages)** and **18. pen-pal pairing.** With
  instant delivery, letters allow immediate private contact; blocking
  doesn't stop mail, and a report would have to disclose private text.
  Pairing by rare contact treats deliberate avoidance as a match. Members can
  start a public exchange thread instead.
- **22. Private one-line thanks.** It still gives authors a tally to check,
  and free text recreates unsolicited letters. A reply remains the only
  reaction.
- **27. Away status shown to others.** Away mode controls mail; showing a
  return date discloses an absence to anyone reading old posts. A member can
  say it in their bio.
- **28. Display name history.** Some renames are made for privacy; showing
  the old name undoes them.
- **32. Reply by email for letters and polls.** Both were rejected (#17,
  #10). Date-finding by thread (#11) already works by email.
- **34. Moderation log visible to all.** Entries include names and, for
  renames, the old title, so a title corrected to remove personal
  information would become readable again. Suspensions are private by
  decision.
- **37. Invite with a personal note.** Slowpost sends no invite email: the
  inviter gets a link and shares it in their own message, with their own
  words.
- **39. Admin health page.** Merged into #41.
- **40. Custom emoji and stickers.** Another set of uploads for the admin
  to curate; ordinary emoji already work.
- **45. Postgres.** A second migration and recovery path and a replacement
  for SQLite's full-text search, with no workload that needs it.
- **46. Federation.** A remote admin could widen who reads a board, and a
  member's deletion can't be verified across both copies.
- **50. Read-only phone view.** Still a phone layout. Digests carry the full
  posts, and opening a thread on a phone would mark it read and drop it from
  the next digest. The print view (#4) may cover older context.
