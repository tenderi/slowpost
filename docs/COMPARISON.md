# Comparing the two layouts

Slowpost has two layouts on trial: cards with a sidebar (the default) and Classic, with rows and no sidebar. This is how to find out which one helps people read ([issue #3](https://github.com/tenderi/slowpost/issues/3)). The decision, due by 2027-02-28, goes into `DESIGN.md`.

Three to six members are enough to see where people get stuck. They are too few for statistics, so write down what happened, not averages.

## Setting up

```sh
cargo run --example compare -- 3 cards      # 3 unread threads
cargo run --example compare -- 40 classic   # 40 unread threads
```

This starts a temporary forum with invented Finnish threads on `http://127.0.0.1:8765` and prints a sign-in link. It never opens a real database and sends no email. Every start has the same threads, so **start it again for each task set**: opening a thread marks it read. Run one at a time, because two forums on the same address share a sign-in cookie. Use the same browser window size for everyone.

A thread with something new is either new altogether or an old one the reader has read up to its second post.

## Round one: cards or rows

Both versions must have the sidebar, the same width and the same colours, so this round uses the throwaway branch `compare-rows-with-sidebar`. There, `cards` is the usual layout and `classic` is the same page with rows in place of cards. The branch is never merged.

Give each reader both versions, with 3 and with 40 threads. Half start with cards, half with rows. Say the task aloud, then stay quiet.

1. "What has happened here since you last visited?"
2. "Continue a conversation you had already started reading." The right place is the first unread post, below the line "Uutta edellisen käyntisi jälkeen".
3. "Read two more conversations." Watch whether they use the next-unread link or go back to the list.
4. "Is there anything left to read? How do you know?" With 3 threads the reader is now caught up; with 40 there are 37 left.

This round says nothing about finding a board: the sidebar is there in both versions.

## Round two: with or without the sidebar

On `main`, compare `cards` with `classic`. These also differ in the header and in where a post shows its author, so note it if either gets in the way.

1. From Home, with 40 unread threads: "Find the board about travel."
2. In the middle of a thread: "Go to the board this belongs to." Then: "Now go to the events board."
3. "Answer this conversation, and quote one sentence from it."

## What to write down

One row per reader and task. Use initials or a number, not names, and keep the notes out of this repository.

| Reader | Round and task | Threads | Version | Shown first? | Done without help | Wrong turns | Where they hesitated, what they said |
|---|---|---|---|---|---|---|---|
| | | | | | | | |

At the end, ask which one they would keep, and why.

## Deciding

- One version is better at the tasks: it becomes the default, and the other is retired with notice.
- Each is clearly better at some task: keep both, and name the tasks in the decision.
- No difference: keep one. Two layouts double the work on every feature.
