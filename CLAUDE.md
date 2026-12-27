# pr-watch-dev

This repository holds PR Watch's development tools (`dev/`, `decisions/`, `DECISIONS.md`, `BUILDING.md`) alongside the sibling `../pr-watch` application repo. None of it ships in PR Watch.

Not loaded by themselves, to keep every session small, after cutting the 165 KB of WORK.md and DECISIONS.md that sessions reread on every reply (2026-10-06). Read before working here.

- **BUILDING.md**: the rules for building; the queues
  live in `~/.pr-watch-dev/queue/{app,bugs,tests,tools}/` (a standalone clone of the private `pr-watch-queue` repo).
- **DECISIONS.md**: the settled choices, one file each in `decisions/`. List the titles in force with
  `sed -n '/\[(Retired/!s/^- \*\*\[\(.*\)\](decisions.*/\1/p' DECISIONS.md`. A title's file:
  `grep -lF "<some words of the title>" decisions/*.md`. Open the files your work touches before deciding anything.
  Never reopen one without the maintainer.

`dev/board-window` (`prw-dev`) builds against sibling `../pr-watch/crates/` and provides the CLI, runners, tray, and standalone `prw-dev board` window. See `docs/development/dev-tools.md` for details. On another Mac: clone `pr-watch` and `pr-watch-dev` side by side, then run `prw-dev run setup`.
