# Concepts

> **Status:** these describe the design. They are not all built yet.

- **Hub:** the CLI you talk to. It plans, reviews and merges. You choose which one.
- **Worker:** a CLI pitcrew runs in the background to complete one task card.
- **Task card:** one small piece of work: a goal, the files in scope, the commands that must
  pass, and a difficulty level.
- **Job:** one attempt to run one card on one worker, in its own git worktree.
- **Brain:** the shared project memory every CLI can read and search.
- **Router:** picks a worker by task difficulty and remaining usage.

## Usage limits

When a worker reports a usage limit, its job is **paused**, not moved to another worker. pitcrew
saves the work so far on the job's branch, waits for the reset (an hour, if the CLI does not say
when), and continues in the same session. Other jobs for that worker wait too; other workers carry
on. Waiting happens inside `pitcrew mcp`; if it stops, the next one picks paused jobs up.

## Risk

pitcrew rates each finished change from the files it touched. Deleting files, or touching
dependencies, CI, build settings, migrations, `pitcrew.toml`, paths that look security or money
related, or anything in `[charter] protected`, is **high** risk: the hub's `job_apply` refuses it
and you merge it with `pitcrew apply <job>`. A change spread over several folders or more than ten
files is medium.

This guards the hub's tools. A hub that can run shell commands could also run `pitcrew apply`, so
keep your hub's own permission prompts on.

## Dashboard

`pitcrew dashboard` prints an address to open in your browser. The page shows what waits for your
approval, a map of the plan (epics, cards, their status and dependencies), every job, how each worker has done, and your organisation chart. You can merge or reject
a waiting change (a rejection's reason is told to the next attempt) and pause or resume new jobs
from it. It stops when you stop the command.

## Ledger

pitcrew records every attempt on your machine: the worker, model, card difficulty and risk, how it
ended, and the tokens and time it used. `pitcrew stats` shows, for each worker, model and
difficulty, how many attempts passed the checks, how many were merged, and the median tokens per
merged card. That last figure counts every attempt on the card, including failed ones. It shows
`-` when a CLI did not report its tokens.

The dashboard can also edit the organisation chart: change who staffs each role in the box under the
chart and press Save. Only the `[org]` table of `pitcrew.toml` is replaced, so comments elsewhere in
the file stay (comments inside `[org]` are lost). A change that doesn't pass the same checks as
`pitcrew config check` is refused with the reason and the file is left alone. Saving changes
`pitcrew.toml`, which cancels the charter approval until you run `pitcrew charter approve`.
