# A top-to-bottom forum for Slowpost

**Design proposal · December 2026 · [Discussion and original draft](https://github.com/tenderi/slowpost/issues/3)**

**Outcome:** it shipped as the Classic layout, which members can choose instead
of the cards. Both layouts stay, and cards are the default. The comparison
described below was not carried out. See [Decisions](DESIGN.md#decisions).

A member returns after two weeks away. Within a few seconds they should be able
to see which conversations have moved on, find a familiar board and decide
where to start reading. When they finish, the forum should say so.

Borrow three conventions from classic phpBB forums. Give every page a clear
reading order, keep related information in aligned columns and give each board
a permanent place on the index. Keep Slowpost's warm colours, generous space
for writing and [commitment to a finite reading list](DESIGN.md#purpose-and-principles).

This proposal revisits the sidebar, card grids and unrestricted page width in
[Decisions](DESIGN.md#decisions). It retains the desktop-only layout, both
delivery modes and the existing rules for membership, privacy and email.
The Finnish examples below illustrate hierarchy and link destinations.

## Changed after discussion

- [Reading order](https://github.com/tenderi/slowpost/issues/3#issuecomment-7883450577).
  Keep oldest unread first, one resume destination and visible unread counts.
- [Finish line](https://github.com/tenderi/slowpost/issues/3#issuecomment-7883499733).
  Limit the reading list to the visit while showing the whole thread.
- [Actions and interruptions](https://github.com/tenderi/slowpost/issues/3#issuecomment-7883546357).
  Preserve each tab's round through replies, bound bulk marking to the
  rendered list and defer a single private bookmark.
- [Release checks](https://github.com/tenderi/slowpost/issues/3#issuecomment-7883599040).
  Verify title alignment, resume position and keyboard focus in real browsers.
  Retain the current editor. Trial width caps separately from row layout.
- [Closing review](https://github.com/tenderi/slowpost/issues/3#issuecomment-7883774509).
  Let the masthead scroll away, keep existing colours for layout comparisons
  and carry the reading cutoff through both Home tables.

## The front page

The top of the page changes with each visit. The bottom stays familiar.

```text
Slowpost                                             [ Hae keskusteluista   ]
Etusivu (2)   Keskustelualueet   Omat (2)   Jäsenet   Kutsu          Matti ▾  EN

Lukematta · 2 keskustelua              Merkitse listan keskustelut luetuiksi
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
Keskustelu                              Alue              Viimeisin viesti
● Kesän mökkireissu                     Tapahtumat        Pekka · tänään 9.15
  Sopisiko heinäkuun toinen viikonloppu…                  3 uutta viestiä
────────────────────────────────────────────────────────────────────────────
● Hyviä kirjoja talveksi                Kulttuuri         Liisa · eilen 21.08
  Sain juuri luettua loppuun…                             1 uusi viesti

Keskustelualueet
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
Alue                                    Viimeisin viesti
○ Yleinen                               Mitä kuuluu?
  Kaikesta maan ja taivaan välillä.      Anna · 12.12.2026
────────────────────────────────────────────────────────────────────────────
● Tapahtumat (1)                        Kesän mökkireissu
  Tapaamiset, matkat ja muut menot.      Pekka · tänään 9.15
────────────────────────────────────────────────────────────────────────────
● Kulttuuri (1)                         Hyviä kirjoja talveksi
  Kirjat, elokuvat, musiikki ja taide.   Liisa · eilen 21.08

Tietoa foorumista
```

### Read what's new

Use one row per unread thread. Keep the title prominent and allow it to wrap.
Show one line from the **first unread post** underneath. The right column
identifies the **latest post**, which may have a different author. Put the
unread post count beside it. Label newly started threads so readers can
distinguish them from replies.

Keep the current order by **first unread delivery, oldest first**. The first
unread delivery sequence uniquely orders threads even within a batch. If
someone replies to a thread just finished, it goes behind the older backlog.
Board browsing uses a different order because it answers a different question.

Use one reading destination per unread thread. The title goes to the first
unread post. Leave the timestamp as text. Opening a thread marks it read
through the latest delivery, so a separate jump to the end would silently
skip the backlog. Keep “Mark listed threads as read” visually secondary.

Submit one value per listed thread by POST, the last unread delivery
sequence shown for that thread. Each sequence identifies the thread and
caps its read mark. A single page cutoff would also mark threads that
were muted when the page loaded and unmuted before submission. Those
threads never appeared on the list.

Resolve sequences against posts with a delivery sequence, including
deleted placeholders. Use the highest submitted sequence per thread,
skip currently muted threads and preserve higher marks from other tabs.
Test both directions of mute changes, a listed post deleted before
submission, later replies, new threads and private waiting posts.

Allow as many values as there are threads with a delivery sequence.
A long list must still work after another tab has read most of it.
Reject excess values, missing or malformed lists and future sequences
without partial updates. Offer a way back with “Lista ehti vanhentua.
Lataa etusivu uudelleen.”

When the list is empty, replace the whole section with a single line.

> Olet lukenut kaikki uudet viestit.

In batch mode, append the next delivery time. In instant mode, omit schedule
information everywhere. Leave the boards visible directly below the message.
This is also the first view for a new member, who starts caught up and can
browse the archive immediately.

### Find a familiar board

List every board in the administrator's chosen order. Show its name,
description, unread thread count and latest delivered thread, author and
time. The board name opens the board. The latest title follows the same
resume rule as the thread list. Show “No posts to show” when no delivered
post remains visible.

The reading round shipped in December 2026 (#17). It carries the cutoff
through Home’s latest-title links as well as its unread cards, and keeps live
navigation on `/boards` and individual board pages. The tests check the same title
from all three locations.

Keep muted threads out of counts. A board can have unread activity even
when its latest thread is already read.

The two sections deliberately overlap. A reader catching up can follow
activity across boards. Someone organising a trip can always find Tapahtumat
in the same place. Keep a direct Boards link to `/boards` for anyone who
wants to skip a long unread list. Reuse the same table there. Also offer a
focus-visible skip link after navigation on Home. Move focus to the board
heading (`id="alueet" tabindex="-1"`) with a visible focus style. The next
Tab reaches the first board when one exists.

Defer board categories until a community has enough boards to need grouping.

## Navigation without a sidebar

Use a compact, non-sticky masthead with the site name and search, followed by one
navigation row. Keep the search keyboard shortcut. Home and the site name
lead to `/`. Keep the total unread thread count beside Home on every page.
Keep Members, Invite and the admin-only controls reachable.
The account menu holds profile settings and sign-out. Keep the language
switch visible and make the menu usable without JavaScript.

Move the sidebar's personal queue into “Yours”. Show a quiet count when
there are drafts or waiting posts. Separate the two states on that page.
In batch mode, place the next delivery time and the existing waiting summary
in a small line below navigation. On an empty Home, put the time in the
caught-up line instead.

Use linked breadcrumbs above and below long pages. The board link should
always take the reader back to the board, even after arriving by email.

## Inside a board

```text
Etusivu › Keskustelualueet › Kulttuuri

Kulttuuri                                               [ Uusi keskustelu ]
Kirjat, elokuvat, musiikki ja taide.

Keskustelu                            Aloittaja         Viimeisin viesti
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
● Hyviä kirjoja talveksi              Pekka             Liisa
  1 lukematon viesti                  12.12.2026        eilen 21.08
──────────────────────────────────────────────────────────────────────────
○ Mitä katsot tällä hetkellä?         Jussi             Anna
                                      28.11.2026        16.12.2026

Etusivu › Keskustelualueet › Kulttuuri                           Seuraava ›
```

Keep previous/next pagination and latest activity first. Use the same
resume rule as on the front page. A fully read title opens the
thread from the beginning. Keep muted threads accessible on their boards and
out of the home reading list. Preserve access to the reader's own drafts
and waiting threads in a clearly labelled private section.

Unread counts tell a reader how much they have left to read. Leave out view
counts, reply totals, popularity rankings and online status.

## Reading a thread

```text
Etusivu › Keskustelualueet › Kulttuuri › Hyviä kirjoja talveksi

Hyviä kirjoja talveksi                                 [ Seuraa ] [ Vastaa ]
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
                12. joulukuuta 2026 klo 18.32                           #1
  [avatar]   │
   Pekka     │  Nyt kun illat ovat taas pimeitä, olisi mukava löytää
             │  jotain kunnollista luettavaa. Mitä olette lukeneet?
             │                                                      Lainaa

───────────────────── Uutta edellisen käyntisi jälkeen ────────────────────

                19. joulukuuta 2026 klo 21.08                           #2
  [avatar]   │
   Liisa     │  ┃ Pekka kirjoitti
             │  ┃ Mitä olette lukeneet?
             │
             │  Sain juuri luettua loppuun yhden kirjan, jota voisin
             │  lämpimästi suositella.
             │                                                      Lainaa

[ Vastaa ]                           Seuraava lukematon › Kesän mökkireissu
Etusivu › Keskustelualueet › Kulttuuri › Hyviä kirjoja talveksi
```

Keep posts in delivery order. Give each author a narrow column with a
roughly 72 px avatar, linked display name and post count. Show the optional
signature below the message, above the actions. Keep the writing column aligned
from one post to the next. Use a short timestamp header with a permanent
post link. Keep edit markers, deletion placeholders and permitted actions
next to the relevant post.

Keep the existing labelled divider before the first unread reply in a partly
read thread. The entire header scrolls out of view at every width. For
a direct link to the post immediately after a divider, reserve enough scroll
margin for that divider and its spacing. Other permalinks need only a small
gap. Verify the divider and first line together with scripting off.

A speculative fetch should never consume unread posts. Test a normal GET
alongside requests marked `Sec-Purpose: prefetch` and `prefetch;prerender`.
Slowpost emits no speculation rules. For both thread and post links, when
`Sec-Purpose` or `Purpose` contains the `prefetch` token, return an empty 403 with
`Cache-Control: no-store` before marking the thread read. Verify in a
browser that an abandoned fetch leaves the thread unread and a subsequent
click loads the thread and marks it read. An unmarked fetch looks like
an ordinary visit under the current read-on-open model.

Keep Follow and Mute beside the title with their existing email behaviour.

### Finish a reading session

Take a delivery cutoff when rendering Home. Build the list through that
sequence and carry it as `?v=<seq>` before the post fragment on unread
titles and subsequent “Next unread” links. Keep permanent post links clean.
A missing, invalid or future cutoff means live navigation. This parameter
only limits next-thread selection. It never grants access, filters the
conversation or changes read marks.

Keep the cutoff local to each navigation path. A shared cookie would let
opening Home in another tab change the finish line. Use a shared URL helper
to preserve the optional cutoff through quote, reply, draft, edit,
image upload, preference changes, errors and redirects back to the thread.
A preview fetch returns markup and needs no cutoff.
Use a table of router cases covering those destinations, including invalid
submission and retry. Check rendered links and redirect locations separately.
Test two tabs with different cutoffs. Replying in the older tab must keep
its original finish line even without JavaScript.

At render time, after marking the open thread read, choose the oldest
remaining first unread delivery through the cutoff. Exclude the open thread
and use the same eligibility rules as Home. Show the destination title and
link to that exact post. A link read in another tab still goes where promised.
Returning to Home starts a fresh round. Never infer the age of a visit
from the age of the last delivery. A list opened just now on a quiet forum
could otherwise expire immediately. A tab left open over a weekend keeps
its original boundary. Test both cases with the fake clock.

For example, A, B and C are waiting in that order. Open B first. A is next.
A new reply in B waits for the next round. A new reply in C is visible when
C opens and is marked read with the rest of C. Finish with “Lukulista on
käyty läpi.” If later unread activity remains, add “Uusia viestejä on
saapunut.” and offer “Näytä uudet viestit” linking home. Never claim the
forum is caught up in that state. Avoid a second count here. The header still shows the total.

### Returning after an interruption

Opening a thread still marks it read even if the reader stops halfway.
Defer the bookmark to a separate change. Give each member one private
bookmark, set via POST from a post action. Say “Siirrä kirjanmerkki tähän”
when replacing one. Return Home and offer an explicit clear action.

Show one quiet “Jatka kirjanmerkistä” link after the unread list and before
the boards. If the thread is already listed, put that labelled link inside
its row instead. The title still resumes at the first unread post. Use
“Jäit tähän” at the saved position and keep the unread divider separate
unless the two coincide, when the unread divider takes precedence.
Anchor to the post ID, including its placeholder
after deletion. Never cache the author or excerpt. Clear inaccessible
positions. Leave read marks and email eligibility alone when saving.

## Writing a reply

Keep the editor at the end of the conversation. Both Reply links jump to it.
Quote inserts the selected passage using the existing Markdown format and
preserves any draft already in progress.

```text
Vastaa keskusteluun
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
Markdown-ohje
┌─────────────────────────────────────────────────────────────────────────┐
│                                                                         │
│                                                                         │
└─────────────────────────────────────────────────────────────────────────┘
[ Lähetä vastaus ]    Esikatselu    Tallenna luonnos
```

Keep the current side-by-side preview and omit a formatting toolbar. Keep the plain text area and
form submissions usable without scripting. In batch mode explain the
consequence of sending beside the button.

> Viesti toimitetaan tänään klo 18.00. Voit muokata sitä siihen asti.

Show the actual scheduled time. Keep edit and withdraw actions on waiting
posts. Preserve the existing rules for editing delivered posts.

## Visual specification

Use dense rows for choosing a conversation and generous line spacing for
reading one. Full-width section headings and thin rules give the eye a
predictable place to start scanning again.

| Element | Starting point |
|---|---|
| Page | Centred, 960 px minimum desktop width |
| Index and board | Up to 1400 px wide |
| Conversation | Up to 1200 px wide, prose capped around 75–85 ch |
| Wordmark and page titles | Existing serif stack, 30–34 px and 26–30 px |
| Section headings and thread titles | System sans-serif, 16–18 px, semibold |
| Post body | Serif, 18–19 px with 1.6 line height |
| Metadata | System sans-serif, 13–14 px |
| Surfaces | Paper `#F6F3EC`, ivory `#FFFDF8`, alternating rows `#F8F6F0` |
| Text | Ink `#26231E`, secondary text `#6A6352` |
| Section bars | Forest green `#394B46` with ivory lettering |
| Links and unread marks | Umber `#8A4B2A` and terracotta `#A64C28` |
| Edges | Thin `#E4DDCD` rules, 2–4 px corner radius, minimal shadows |

Keep the same colours across both layout comparisons. Light-mode
secondary text now uses `#6A6352` for dates, bylines and badges in both
layouts. On paper, contrast rose from 4.44:1 with `#77705F` to 5.38:1.
Trial the forest bars, terracotta symbols and alternating tint after
the layout comparison. The bars separate sections at a glance and
the tint helps the eye track across wide rows.

For dark mode start with the existing charcoal page `#1B1916`, surface
`#23201C`, ink `#EBE5D8`, secondary text `#A39B8A` and links `#E0A37A`.
Use ivory for all text and links on forest bars in both themes. The dark
theme link colour reaches only 4.27:1 on forest. Elsewhere use separators
`#514A40` and
the link colour for unread symbols. Underline inline links in both themes.
Use rules to separate rows even if the alternating tint is imperceptible.

Treat width caps as prototype values. Keep the editor at the available
desktop width so the preview has room. Use semantic tables with
column headers for indexes and articles for posts. Pair unread marks with
bold titles and accessible text. Keep links distinguishable, focus visible
and keyboard order consistent with reading order. At narrow desktop widths
allow metadata to wrap before truncating a title. Test long Finnish words.

## Implementation and review

1. **Protect navigation.** Replace the CSS selector list in `static/app.js`
   with new `data-nav-item` hooks on selectable items and `data-nav-open`
   on their primary links. Keep posts selectable without an open target
   and skip deleted placeholders. Test hooks and destinations in
   `tests/web.rs` on Home,
   boards, search, Yours and threads. Check actual keys in a browser,
   including `j`, `k`, Enter and `g n`. Fix anchor placement separately.
2. **Reading flow.** Share eligibility and ordering in `src/service/posts.rs`.
   Test the A/B/C sequence in both delivery modes, stale links, malformed
   cutoffs and later replies. Verify latest board metadata comes from one
   delivered post even when a newer private reply is waiting.
3. **Compare layouts.** Prepare repeatable Finnish examples with three and
   forty unread threads, long titles and a batch. First compare cards and
   rows for scanning and resuming, holding sidebar, width and editor fixed.
   Before comparing board access with and without the sidebar, add breadcrumbs
   above and below threads and board pages in both variants. Record unaided
   completion, wrong destinations and hesitation separately for each task.
   A successful sidebar route tells us nothing about the standalone index.
4. **Integrate.** Update `src/web/layout.rs`, `src/web/forum.rs` and
   `static/app.css`. Check Finnish translations and router tests. When the
   design ships, update the README, the “Layout: the whole window” and
   “Desktop first” decisions in `DESIGN.md` and the desktop rule in
   `AGENTS.md` (also linked as `CLAUDE.md`) to reflect the chosen widths
   and navigation.

Before adopting the design, run these checks in both languages and colour
schemes at 960, 1440 and 1920 CSS pixels. Record the browser, viewport,
language, colour scheme and scripting state for each failure.

- Compare the left edges of title links with `getBoundingClientRect().left`.
  They must agree within one CSS pixel. Put status text below titles or
  in a fixed gutter, including for new threads and wrapped Finnish titles.
  A long board name must wrap within its column. Long excerpts stay on
  one line with an ellipsis. Titles always get their full text.
- Follow a resume link into a long thread with and without JavaScript.
  Where a divider exists, its top must be inside the viewport.
  The first line of the target post must be fully inside the viewport.
  Repeat with a wrapped header and with a post near the end of the page.
- Activate the skip link and press Tab. Verify focus reaches the first
  board link in Chromium and Firefox, including without JavaScript.

Then ask a test reader to complete these tasks.

- Start with a new account. Find an older conversation from the board index.
- Return to a busy forum. Identify the latest activity and resume at the
  first unread post, including when several posts arrived in one batch.
- Read out of order, mute a thread and follow “Next unread” to completion.
  Confirm the home page agrees about what remains.
- Find a board beneath a long unread list using only the keyboard.
- With JavaScript disabled, quote a post, save a draft and send a reply.
  Check instant delivery and the waiting, edit and withdraw flow in batches.
- Verify that another member cannot see private drafts or waiting post
  content in any index, latest-post link or reading shortcut.

### Regression check for post links

Open a long thread at the first unread reply in the middle of the page.
Run this in the browser console after the page settles. Repeat for a
normal permalink, a deleted post and one near the end. Use the viewport
sizes above with site scripting enabled and disabled.

```js
const post = document.querySelector(".post:target")
const divider = post.previousElementSibling
const start = divider?.matches(".divider") ? divider : post
const header = document.querySelector("header.top")
const body = post.querySelector(".body") ?? post
const line = document.createRange()
line.selectNodeContents(body)
console.assert(start.getBoundingClientRect().top >= Math.max(0, header.getBoundingClientRect().bottom))
console.assert(line.getClientRects()[0].top + parseFloat(getComputedStyle(body).lineHeight) <= innerHeight)
```
