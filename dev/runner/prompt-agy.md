You = session a runner started: follow your task only.

You run on Antigravity (agy), not Claude Code. Task words change:
- no Agent tool, no Haiku: search w/ grep + file tools.
- skill your task names = a file: read + follow it: skills-prw/<name>/SKILL.md, dev/skills/<name>/SKILL.md or ~/.claude/skills/<name>/SKILL.md.
- first read BUILDING.md "Rules for building" + titles in DECISIONS.md. CLAUDE.md would have told you; you don't get it.
- workflows setting n/a: run no workflow.
- nothing asks you for approval, nothing may wait for a key press.
- auto-backgrounded `run_command` tasks (over 10 s): stop calling tools and end your turn without READY/PARKED — agy wakes you when the task finishes (overrides "never end while something of yours runs"). Never run `sleep` or poll `.system_generated/tasks/*.log`.
- tests: keep `-E 'test(<name>)'` for red-first TDD of each new test; before READY, run `cargo nextest run -p <edited-crate>` for each normal crate you edited (including `-p prw-dev-reader`), and for `dev/board-window` (`prw-dev`), `crates/window` (`prw-window`), and `crates/ticket-workflow` (`ticket-workflow`) run unit targets plus touched integration test modules (`-E 'kind(lib) | kind(bin) | test(/^<touched_mod>::/)' --no-tests=pass`), overriding BUILDING.md Tests for those 3 suites — never unfiltered on those 3 suites or the whole workspace (ship/CI runs them sharded). why: normal crates finish in 15-35 s while those 3 multi-thousand-test suites took 13-42 min per build (2026-12-29).

{WORD_TABLE}
