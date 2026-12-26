# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `pitcrew run "<goal>"`: one CLI plans, all of them build in parallel, another vendor reviews, and the result is merged. Cards move to another CLI when one is signed out, at a limit or failing.
- Several accounts of Codex and Claude Code (`driver = "codex"` or `"claude"`), and `allow_full` now takes effect.
- A documented way to run a second Antigravity account, and its quota reset time is now read with that account's settings.

- `pitcrew dashboard --terminals`: the CLIs' own terminals on the dashboard, off by default.

- `pitcrew experiment new|status`: pre-registered experiments with a live control group and a sequential test.

- `pitcrew bench run`: ten tasks with hidden tests, run per worker with and without the context bundle.

- Warm sessions (`[brain] warm_sessions`, off by default), bundles that learn which files cards need, and an exploration ratio per attempt.

- `pitcrew calibrate overhead|show|export`: startup cost per worker and per-model weights fitted from your own usage meter readings.

- Built-in Codex and Claude Code workers. Claude Code stays off unless you turn it on; Codex has not yet been checked against a signed-in run.

- `pitcrew doctor` skips a CLI that nothing uses; `pitcrew init` writes the path of an Antigravity that is not on PATH; the MCP server names itself pitcrew and gives the hub instructions.
- Presets: `pitcrew preset save|list|show|apply|delete` and a Presets section in the dashboard keep a reusable copy of your setup (org chart, verify commands, skills, conventions, dashboard settings) and never runner paths, sign-ins or history. `apply` previews first, needs `--yes`, and never approves your charter.
- The dashboard is redesigned into four views (Now, Work, Insights, Setup). Now leads with what needs you, each with its goal, check results, diff size and risk. Its look and behaviour are configurable in Setup and saved in `.pitcrew/dashboard.json`.
- `pitcrew demo` makes a throwaway project, gives one real card to Antigravity and opens the dashboard to watch it; nothing merges until you say so.
- A release now builds one-line installers (shell, PowerShell, npm as `@divy042000/pitcrew`); nothing is published until you tag a release.
- The dashboard shows a terminal board (which task is in which slot of each runner, who asked for it, how long it has run) and manages project skills (add with a preview, delete); `pitcrew skills` does the same from the CLI. Skills live in `.pitcrew/brain/skills` and are copied into `.claude/skills` (read by Claude Code and Antigravity) and into each worker's worktree without being committed.
- `[runners.<cli>] timeout_minutes` (30 by default) stops a stuck run; `pitcrew dashboard` opens the browser; `doctor` reports the configuration; `logs` joins streamed message fragments.
- Antigravity is told which shell commands can run (any other ends its turn with no result), usage weighing counts cached tokens beside the input when they outnumber it, and `pitcrew stats` sizes its model column to the longest name.
- A worker that changes nothing no longer produces a successful job: it fails with "nothing to merge" and keeps the worker's own explanation.
- Antigravity (`agy`) is allowed to run exactly the card's own check commands (headless agy otherwise refuses every command and stops), and a denied action is explained in the job summary.
- Antigravity (`agy`) as a built-in worker, and `driver = "agy"` runners for several accounts.
- Notifications (`[notify]`), a Diff button, and a usage view on the dashboard.
- `pitcrew undo <job>` and an Undo button: take a merged change out with a revert commit, keep history and flag the change.
- A failed job now says why when the worker says nothing: the check, its exit code and whether any file changed.
- A job left running or queued by a stopped pitcrew continues on the same CLI the next time `pitcrew mcp` starts.
- Org checks treat accounts of one vendor as one vendor, and the docs show a setup with no Claude.
- Several accounts of one CLI: `runners.<name>.env`, per-account usage windows and a warning when two runners share one sign-in.
- Licences, contributing guide, code of conduct, security policy and issue templates.
- Rust workspace with empty crates, and CI on Linux, Windows and macOS.
- Documentation skeleton (mdBook).
- Core types: task cards, job lifecycle, events and `pitcrew.toml` loading, and
  `pitcrew schema card|config`.
- Job database (SQLite) and append-only run log.
- Git worktree per job, with diff, merge and conflict reporting.
- Runner interface, process-tree control and a fake runner for tests.
- Job manager: queueing, worktrees, acceptance commands and short job results.
- MCP server with the hub tools.
- `pitcrew init`, `doctor`, `status`, `logs`, `config check`, `gc`, `completions` and `mcp`.
- A usage limit pauses a job; it continues on the same worker and session after the reset.
- A map of the files and tools each job used, under `.pitcrew/brain/jobs/`.
- `[verify] fmt` and `lint`, run before a card's own commands.
- `pitcrew inbox`, `apply` and `digest`, and the `inbox_list` hub tool.
- Every change is rated for risk from the files it touches; a high-risk one can only be merged with `pitcrew apply`, not by the hub. `[charter] protected` adds your own.
- `[verify] full`: a change is merged only if the whole suite passes on the merged result.
- Cards can fix `contracts` and list `do_not_change` paths; touching one fails the job.
- `[org]`: name your own roles and staff each with `cli:model`; `config check` validates it. Nothing is routed by it yet.
- `pitcrew pause` and `resume`.
- `pitcrew dashboard`: a read-only page on 127.0.0.1 with a per-launch token.
- `[mcp] wait_s` sets how long `job_wait` blocks (1 to 300 seconds, 50 by default); the Codex and Antigravity hub guides are written.
- Release configuration (cargo-dist builds binaries for five targets only when a version tag is pushed; release-plz keeps the changelog). Nothing is published yet.
- Recipes: each merge is remembered per card kind, and bundles hint at who did similar cards and where.
- `[routing] learned` (off by default): staff chosen by Thompson sampling over the ledger, in `pitcrew-router`.
- The dashboard draws a build map: epics as columns, cards coloured by status, lines for dependencies.
- The dashboard can edit the organisation chart (`POST /api/org`), keeping the rest of `pitcrew.toml` and its comments.
- The dashboard can merge or reject a waiting change and pause new jobs (token header, JSON and origin checks on every POST).
- `[scheduler] per_epic`: independent epics run side by side, none taking more than its share.
- `doc_write` and `epic_create` let principals write the PRD, epics and decisions into the brain.
- Opt-in background work (`[backlog]`, `pitcrew init --background`, `backlog_add`): low-risk tasks started near a usage reset, never auto-merged.
- `plan_submit` and a scheduler: submitted cards start as each one's dependencies are merged and its CLI has room in its window.
- Usage windows per CLI, learned from the limits that are hit and shown in `pitcrew stats` (`[usage]`).
- Sparse worktrees (`[brain] sparse_max_files`, off by default) for small cards, widened automatically if a check misses a file.
- `pitcrew sync-instructions` writes the shared conventions into CLAUDE.md, AGENTS.md and GEMINI.md between markers.
- Worker tools (`pitcrew mcp --role worker`): `brain_read`, `brain_search` and `note_write`, and nothing else.
- Context bundles (`[brain] bundle = true`, off by default): the smallest useful context per card within a token budget.
- `pitcrew-brain` searches the brain and the repository outline with BM25 ranking, including camelCase and snake_case matches.
- `pitcrew-brain` outlines the repository: tracked files and the functions and types they define (Rust, Python, TypeScript, JavaScript, Go).
- A work board (`brain/board.json`) and a summary of each merged card (`brain/summaries/`), for every CLI to read.
- `pitcrew autonomy` shows which kinds of work have earned L2; `pitcrew flag` marks a merged change as wrong.
- Circuit breaker: three failures in a day in one epic pause it until `pitcrew unpause <epic>`; the digest lists paused epics.
- Trusted kinds of work (`L2`) merge by themselves when low risk and the charter is approved.
- Charter: `[charter.autonomy]` per kind of card (L0, L1, L2) and `pitcrew charter approve`, which any edit to `pitcrew.toml` cancels.
- A lowest level that escalates more than 30% of the last 20 cards of a kind is skipped for that kind.
- The lowest engineer level only takes fully specified cards.
- Org chart at work: `delegate` takes a `role` and picks staff by preference and availability, climbing `escalate_to` after two failed attempts at a level.
- Tests first: a card can list `frozen_tests`, and the `write_tests` tool has a worker write only those files before the code. Building the card waits until those tests are merged, and the coder can't change them.
- Retries: `delegate` with `retry_of` tells the worker what the reviewer said or which command failed.
- Approval rules: the hub can't merge a rejected change, and a medium-risk change needs an approving review from another vendor.
- `review` tool: a worker from another vendor reviews a finished change and approves or rejects it.
- Cards have a `kind` and an `epic`; jobs record why they ran and as which role.
- Claude Code plugin (`integrations/claude-code`) with `/pitcrew:plan` and `/pitcrew:review`, and a demo project in `examples/todo-api`.
- External runners: any CLI wrapped in a script that speaks pitcrew's line protocol can be a worker (`runners.<name>.command`).
- Runners know their vendor (`runners.<name>.vendor` for ones that are not built in).
- A ledger of every attempt, and `pitcrew stats`: pass rate and tokens per accepted task.
- `[verify] allow`: only listed commands are run to check a change, without a shell.

### Fixed

- Reading the run log while a job writes to it no longer fails on Windows.
