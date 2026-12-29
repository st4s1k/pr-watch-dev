---
name: mode
description: Check or switch the dev chat mode (normal, auto, or away) in ~/.pr-watch/dev-mode.json. Use on /mode, /mode normal, /mode auto, /mode away, or when the maintainer says they are going away or are back.
allowed-tools: Bash(dev/board-window/target/release/prw-dev run mode *)
metadata:
  skill-docs-version: "11"
---

Three lowercase modes: `normal`, `auto`, and `away` (DECISIONS "Three dev chat modes: normal, auto, and away (2026-12-29).").

- **No argument (`/mode`):** run `dev/board-window/target/release/prw-dev run mode` and show the mode (and the notes count if `away`).
- **`auto` (`/mode auto`):**
  1. Run `dev/board-window/target/release/prw-dev run mode auto`.
  2. Reply with `Mode: auto.`
  3. While `auto`: decide every reversible choice alone (state pick, reason, downside, then act), ask no quiz (`ask_question` / `AskUserQuestion`) and no open question, and stop only on destructive actions or settled DECISIONS reversals. Do not write `~/.pr-watch-dev/topics/away.md`.
- **`away` (`/mode away`, or when the maintainer says they are going away):**
  1. Run `dev/board-window/target/release/prw-dev run mode away`.
  2. Reply with `Mode: away.`
  3. While `away`: decide every reversible choice alone, ask no quiz (`ask_question` / `AskUserQuestion`) and no open prose question, send no phone push, and record any blocker as a waiting topic in `~/.pr-watch-dev/topics/` (or a short entry in `~/.pr-watch-dev/topics/away.md`) for when the maintainer returns.
- **`normal` (`/mode normal`, or when the maintainer says they are back):**
  1. Run `dev/board-window/target/release/prw-dev run mode normal`.
  2. Reply with `Mode: normal.`
  3. If returning from `away`, check `~/.pr-watch-dev/topics/away.md` and `~/.pr-watch-dev/topics/*.md` and briefly summarize anything new recorded while away.
