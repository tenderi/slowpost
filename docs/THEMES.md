# Themes

A theme changes how the forum looks to one member: colours, fonts, the size of the text, how round the corners are, and how buttons, menus, headings and lists are drawn. It never changes what anyone can read or do.

Members choose a theme under **Profile → Theme** (`/themes`). The built-in themes are Paper (the default look), Dark, High contrast, Forest and Sepia; their sources are in [`themes/`](../themes). Anyone can copy one and change it, or write a theme from scratch. A theme is private to the person who wrote it until they tick **Share with the forum**. After that, everyone can use it and copy it. An admin can make a built-in or shared theme the forum's default, which also applies to the sign-in page. Members who never chose a theme get the default.

Admin mode (using a linked admin account) has a red and white theme of its own, whatever the account has chosen. It isn't in the list, can't be copied or made the default, and a theme with its colours can't be saved. The striped band above the page is not something a theme can set.

## The format

One setting per line, as `key = value`. Lines starting with `#` are comments. Anything left out keeps the built-in value, so an empty theme is the default look.

```
# Lines starting with # are comments.
scheme = both
accent = #2a5d8a
buttons = filled
nav = pills
radius = 10
post-font = humanist

[dark]
accent = #8fbce6
```

### Colours

Write colours as `#rrggbb` or `#rgb`.

| Key | Used for |
|---|---|
| `bg` | the page background |
| `surface` | posts, cards, boxes and fields |
| `text` | text |
| `muted` | secondary text: times, counts, hints |
| `line` | borders and rules |
| `accent` | links, primary buttons, the current menu item |
| `accent-text` | text on an `accent` background |
| `ok`, `ok-bg` | notices |
| `bad`, `bad-bg` | errors and the danger button |
| `waiting` | posts waiting for their batch |
| `chip` | badges and the board name in a thread |
| `bar`, `bar-text` | section bars (`headings = bars`) |
| `stripe` | every other row (`rows = stripes`) |

`scheme` says which palettes a theme has:

- `both`: the colours at the top are for light mode. Colours under a `[dark]` section are used when the device asks for dark mode. Any colour you leave out of `[dark]` keeps the built-in dark value.
- `light` or `dark`: one palette, used whatever the device prefers. The colours at the top are that palette, and there is no `[dark]` section.

Only colours can go under `[dark]`.

### Everything else

| Key | Values | Default |
|---|---|---|
| `radius` | corner rounding, 0–20 (px) | 10 |
| `border` | border width, 0–3 (px) | 1 |
| `text-size` | base text size, 15–21 (px) | 17 |
| `buttons` | `classic` (outlined, primary filled), `filled` (all filled with the accent), `outline` (all outlined), `text` (no box, like links) | `classic` |
| `nav` | the header and tab menus: `plain`, `underline` (the current item underlined), `pills` (the current item in a rounded box) | `plain` |
| `headings` | `plain`, or `bars` (section headings and table heads on a coloured bar) | `plain` |
| `rows` | `plain`, or `stripes` (every other row of a list tinted) | `plain` |
| `density` | the space between posts and rows: `normal`, `compact`, `roomy` | `normal` |
| `ui-font` | menus, buttons and labels: `sans`, `serif`, `humanist`, `rounded`, `oldstyle`, `mono` | `sans` |
| `post-font` | the text of posts: the same choices | `serif` |

Fonts are the ones already on the reader's computer (system font stacks). A theme can't load fonts or images.

## Readability check

A theme can't be saved if any text would be hard to read. Each text colour (`text`, `muted`, `accent`, `ok`, `bad`, `accent-text`, and `bar-text` when bars are on) must have a contrast of at least 4.5:1 (WCAG AA) against the background it sits on, in every palette the theme has. That includes links in posts waiting for their batch (`accent` on `waiting`), and links on notes and error messages (`accent` on `chip` and `bad-bg`). A theme saved before links on notes and error messages were checked stays in use. It can be renamed, shared or unshared as it is, but its next change has to mend them. Danger buttons, such as Delete, have a `bad-bg` background in every button style except `classic`, so their `bad` text stays readable on striped rows. The editor names each failing pair and its ratio. Borders that barely differ from the background (under 1.15:1) only get a warning.

The **Preview** button shows the editor page itself in the theme, even one that fails the check, so you can see the problem.

## Limits

A theme is at most 4,000 characters. A member can have 20 themes, and a name is at most 60 characters. When a member leaves and takes their posts, their themes go too. Their data export includes them (`themes/<id>.theme`).
