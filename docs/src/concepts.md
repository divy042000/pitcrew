# Concepts

> **Status:** these describe the design. They are not all built yet.

- **Hub:** the CLI you talk to. It plans, reviews and merges. You choose which one.
- **Worker:** a CLI pitcrew runs in the background to complete one task card.
- **Task card:** one small piece of work: a goal, the files in scope, the commands that must
  pass, and a difficulty level.
- **Job:** one attempt to run one card on one worker, in its own git worktree.
- **Brain:** the shared project memory every CLI can read and search.
- **Router:** picks a worker by task difficulty and remaining usage.
