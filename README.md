# pr-watch-dev

The autonomous development factory for [PR Watch](https://github.com/st4s1k/pr-watch).

This repository holds the development tooling that builds, tests, reviews, and releases PR Watch. None of this code ships inside the PR Watch application.

## What is inside

- **`dev/board-window/` (`prw-dev`)**: the Rust CLI, background runners, watchdog, optimizer, usage pace gate, menu bar tray (`prw-dev tray`), and standalone egui devboard window (`prw-dev board`).
- **`dev/cargo-slot/` (`prw-cargo-slot`)**: a lightweight `rustc-wrapper` that limits concurrent Rust compiler invocations on the local machine.
- **`dev/ticketboard/`**: standalone ticket board reader.
- **`dev/runner/`, `dev/specs/`, `dev/skills/`, `dev/agents/`, `dev/memory/`**: runner prompts, design specs, skills, subagent definitions, and operational notes.
- **`DECISIONS.md` and `decisions/`**: architectural and process decisions.

## How it works

Five queue lanes (`app`, `bugs`, `tests`, `tools`, `refactor`) pull work items from the separate private `pr-watch-queue` repository (`~/.pr-watch-dev/queue`). Each lane plans, builds in an isolated git worktree, runs checks locally and in CI, and lands commits to `main`.

- **Watchdog**: monitors stalled lanes, runs doctor sessions on failures, triggers queue grooming, and cuts releases when changes are ready.
- **Usage pace gate**: tracks subscription and API usage across the week and holds non-urgent builds when pace is ahead of budget.
- **Optimizer**: tracks build and test timings and queues focused tooling improvements.
- **Standalone devboard (`prw-dev board`)**: an egui desktop window showing Lanes, Build usage, Build activity, Build alerts, Topics, and Build settings.

## Layout and building

This repository expects the sibling `../pr-watch` checkout beside it:

```text
<workspace>/
  pr-watch/       # the application workspace (crates/)
  pr-watch-dev/   # this repository (dev/)
```

`dev/board-window/Cargo.toml` links shared UI and core crates from `../../../pr-watch/crates/...`.

Build `prw-dev` and open the standalone devboard:

```sh
cargo build --release --manifest-path dev/board-window/Cargo.toml
./dev/board-window/target/release/prw-dev board
```

Set `PR_WATCH_REPO` if `pr-watch` lives somewhere other than `../pr-watch`.
