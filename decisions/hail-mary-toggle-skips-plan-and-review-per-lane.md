---
name: hail-mary-toggle-skips-plan-and-review-per-lane
date: 2026-12-27
section: how-we-build
state: in force
---

# Hail Mary toggle on each lane skips plan and review and runs one batch build per lane (2026-12-27).

Each build lane on the devboard has a Hail Mary switch persisted as `hailMary` in `state/sessions.json`.
You can also set it with `prw-dev run set-setting <lane> hailMary true|false`.

When Hail Mary is on for a lane, the runner skips both the plan and review stages.
It caps that lane to one active worker and runs one batch build in its warm local worktree.
Each batch takes up to five queued items, writes one commit per item, then compiles, tests, and pushes once.
After the push lands, every shipped item in the batch is marked done.
Any item omitted from the batch commits is retried alone on the next pass.

Why: clearing a large backlog item by item pays plan, review, and full cargo check costs on every small fix.
Batching a lane in its warm worktree trades review rounds for fast throughput when the maintainer chooses it.
The maintainer approved this toggle and batch flow on 2026-12-27.
