# Concepts

> **Status:** these describe the design. They are not all built yet.

- **Hub:** the CLI you talk to. It plans, reviews and merges. You choose which one.
- **Worker:** a CLI pitcrew runs in the background to complete one task card.
- **Task card:** one small piece of work: a goal, the files in scope, the commands that must
  pass, and a difficulty level.
- **Job:** one attempt to run one card on one worker, in its own git worktree.
- **Brain:** the shared project memory every CLI can read and search.
- **Router:** picks a worker by task difficulty and remaining usage.

## Ledger

pitcrew records every attempt on your machine: the worker, model, card difficulty and risk, how it
ended, and the tokens and time it used. `pitcrew stats` shows, for each worker, model and
difficulty, how many attempts passed the checks, how many were merged, and the median tokens per
merged card. That last figure counts every attempt on the card, including failed ones. It shows
`-` when a CLI did not report its tokens.
