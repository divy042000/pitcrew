# Configuration

Settings live in `pitcrew.toml` at the top of your repository. Every setting is optional. Run
`pitcrew config check` after editing it, and `pitcrew schema config` for the full format.

```toml
config_version = 1
hub = "claude"            # claude, codex or agy

[runners.codex]
# path = "C:/tools/codex.exe"   # only if it isn't on PATH
max_parallel = 2

[runners.claude]
enabled = false           # Claude Code as a worker is opt-in

[permissions]
default = "edit"          # read_only or edit

[verify]
# Commands pitcrew may run to check a worker's change, by how they start.
allow = ["cargo test", "cargo clippy"]
# Run on every change first; a failure stops the checks.
fmt = "cargo fmt --check"
lint = "cargo clippy -- -D warnings"
# The whole suite. A change is merged only if this passes on the merged result.
# It runs in a fresh copy, so expect a full build each time.
full = "cargo test"

[logs]
redact = false            # true: keep lengths, not prompt or output text
```

## Allowed commands

A task card lists commands that must pass. pitcrew runs one only if it starts, word for word,
with an entry in `verify.allow`. `"cargo test"` allows `cargo test -p core`, but not `cargo build`.

- Commands run without a shell, so pipes, `&&`, redirects and variables are refused.
- A bare program name is looked up on PATH, never in the worktree.
- An empty list allows nothing. `pitcrew init` fills it in for Cargo, npm, Python and Go projects.

The list limits what a card can ask for. It is not a sandbox: see
[Vendor terms and safety](terms-and-safety.md).

## Organisation

You can name your own roles and give each a list of `cli:model` choices, most preferred first.
`config check` validates the chart. Give `delegate` a `role` instead of a `cli` and pitcrew picks
the role's first staff member whose worker is turned on and not at a usage limit. After two
attempts at a level that failed or were rejected, the card goes to that level's `escalate_to`;
when the top level has failed twice, `delegate` says the card needs re-planning.

The lowest rung of a ladder (an engineer that escalates upwards and that nothing escalates to)
only takes fully specified cards: `files_in_scope`, acceptance commands, and `contracts` or
`frozen_tests`. A vaguer card is refused with a list of what is missing, so the smallest models
aren't asked to make design decisions.

If more than 30% of the last 20 cards of one kind that started at the lowest level had to move up,
new cards of that kind start one level higher (a `skip_level` line is written to the log). The
ledger, which `pitcrew stats` reads, is what counts.

```toml
[org.cto]
kind = "principal"        # principal, manager, lead, engineer, qa or reviewer
staff = ["claude:opus"]

[org.lead]
kind = "lead"
staff = ["codex:your-model"]
reports_to = "cto"

[org.sde1]
kind = "engineer"
staff = ["agy:your-model", "codex:your-small-model"]
reports_to = "lead"
escalate_to = "sde2"

[org.sde2]
kind = "engineer"
staff = ["agy:your-strong-model"]
reports_to = "lead"
```

A role's `staff` list says who does its cards. With `[routing] learned = true`, pitcrew picks among a role's staff by how each has done so far; otherwise it takes the first with room.

## Charter and autonomy

The charter says what agents may do without asking you. It is the part of `pitcrew.toml` that only
you should change.

```toml
[charter]
protected = ["docs/legal"]          # changes here always need you

[charter.autonomy]                  # by kind of card; a kind that isn't listed is L1
tests = "L2"
docs = "L2"
feature = "L1"
chore = "L0"

[charter.weekly_tokens]             # how much you are willing to spend per worker each week
codex = 5000000
```

- **L0**: agents may plan the work but not start it.
- **L1**: agents do the work; every change waits for approval.
- **L2**: low-risk changes are merged without waiting, once you have approved the charter.

Autonomy only takes effect after `pitcrew charter approve`. The approval is a fingerprint of
`pitcrew.toml` and `.pitcrew/brain/charter.md`, so any edit to either cancels it until you
approve again. `pitcrew charter status` says where things stand.

An `L2` kind merges by itself only when all of these hold:

- the charter is approved, and is still exactly the one that was approved when pitcrew started
  (edit and re-approve while it runs, and it waits until you restart pitcrew);
- the change is rated low risk, and it passed its checks;
- no reviewer rejected it. Medium and high risk changes always wait, as before.

Each automatic merge is written to the log as `auto_merge`; one that was held back as
`auto_merge_skipped`, with the reason.

## Circuit breakers

When three things go wrong in one epic within a day (a job fails its checks, a reviewer rejects a
change, or the full-suite merge gate refuses one), pitcrew pauses the epic: `delegate` refuses its
cards and `pitcrew digest` lists it first. Look at what went wrong, then run
`pitcrew unpause <epic>`, which also forgets the failures counted so far. Cards that belong to no
epic have no breaker; the engineer ladder stops them instead.

## Earning autonomy

`pitcrew autonomy` shows, for each kind of card, its level, how many changes were merged and how
many of them nobody found fault with. A kind is suggested for L2 after at least 20 merges, 95% of
them clean, and none of the latest 20 flagged. pitcrew only suggests; changing the level is your
edit to `pitcrew.toml`, followed by `pitcrew charter approve`.

If you want a merged change gone, `pitcrew undo <job>` (or the Undo button on the dashboard) adds a new commit
that takes it out. History is kept, the card is open again, and the change counts as flagged. It refuses
if you have uncommitted changes or if the revert would conflict, and then changes nothing.

If a merged change turns out to be wrong, `pitcrew flag <job> "what was wrong"` counts it against
its kind. If that kind is at L2, the command prints the line that lowers it to L1. pitcrew never
edits `pitcrew.toml` itself, because that would cancel your approval of the charter.

## The brain and context bundles

```toml
[brain]
bundle = false          # off until it has been measured to help
budget_tokens = 8000
sparse_max_files = 0    # 0 = off; e.g. 3 gives cards naming up to 3 files a smaller checkout
```

With `bundle = true`, each worker is given the smallest useful context instead of every file the
card names: the project conventions, the card's own references, its interfaces, summaries of the
cards it depends on, and the best search hits for its title and goal, always in that order so a
CLI's prompt cache can reuse the start. Whatever doesn't fit in `budget_tokens` is named at the end,
so the worker knows what exists.

## One set of conventions for every CLI

Write your project's conventions once in `.pitcrew/brain/conventions.md`, then run
`pitcrew sync-instructions`. It puts them between `<!-- pitcrew:start -->` and
`<!-- pitcrew:end -->` in `CLAUDE.md`, `AGENTS.md` and `GEMINI.md`, adds the block to the end of a
file that doesn't have one yet, and never touches text outside the markers. A file that doesn't
exist is skipped unless you pass `--create`.

`GEMINI.md` is the file the Gemini CLI reads; the name Antigravity reads has not been confirmed,
so check it before relying on this for that CLI.

With `sparse_max_files` above 0, a card that names that many files or fewer gets a worktree holding
only the folders those files are in (plus the files at the top of the project). If one of its
checks then fails with a "file not found" message, pitcrew widens the worktree to everything, once,
records a `widened` event and runs the checks again.

## Skills

Project skills live in `.pitcrew/brain/skills/<name>/SKILL.md` and are managed with
`pitcrew skills`. Each time a job creates a worktree (and on `pitcrew skills add`, `remove` or
`sync`), pitcrew copies them into the folders listed in `[skills] targets` (default
`[".claude/skills"]`, which is read by both Claude Code and Antigravity) and excludes them from
commits via `.git/info/exclude`. Pitcrew only writes or removes folders that carry its
`.pitcrew-managed` marker; your own skill folders without the marker are left untouched.

## Usage windows

CLIs don't say how much allowance is left, so pitcrew learns it. It counts the tokens it sends to
each CLI in the current window (uncached input once, cached input a tenth, output five times), and
each time the CLI says its limit was reached it notes that count. The estimated allowance is the
median of the last 20 hits. Until the first hit pitcrew only knows what it has used, and
`pitcrew stats` shows "learning". The counts are kept in `.pitcrew/pitcrew.db`, so they survive
restarts.

```toml
[usage]
window_hours = 5

[usage.weights]
"codex:big-model" = 2.0   # a model whose tokens use the allowance faster
```

## Background work (off by default)

Background work spends allowance that would otherwise expire unused: low-risk tests, docs or
refactoring, started near the end of a usage window. It is off unless you turn it on, with
`pitcrew init --background` or by writing `[backlog] enabled = true`.

```toml
[backlog]
enabled = true
goals = ["raise test coverage", "keep the docs current"]
reserve = 0.3              # share of the allowance kept for your own work
max_unreviewed = 10        # stop while this many background changes wait for you
stale_days = 7             # unreviewed changes older than this are dropped
quiet_minutes = 20         # the hub must have been unused this long
reset_within_minutes = 60  # only start this close to a window's reset
daily_tokens = { codex = 200000 }   # a CLI not listed gets none
```

The hub adds a card with `backlog_add`. The card must be low risk, of kind tests, docs or refactor,
and set `backlog_goal` to a position in `goals`. It starts only when every condition holds: the hub
has been quiet, the CLI's window resets soon (so pitcrew must already know when), allowance is left
after the reserve, today's budget for that CLI isn't spent, and fewer than `max_unreviewed` changes
are waiting. A background change never merges itself, whatever the autonomy level; it waits in the
inbox for you.

## Running epics side by side

```toml
[scheduler]
per_epic = 2   # most cards of one epic running at once; 0 means no limit
```

When cards are submitted with `plan_submit`, the scheduler takes one card from each epic in turn and
never runs more than `per_epic` cards of one epic at once, so a large epic can't keep every worker
from another. A card with no epic counts as an epic of its own. The workers' own `max_parallel`
limits still apply.

## Learned routing (off by default)

```toml
[routing]
learned = true
```

By default a card goes to the first available entry in its role's `staff` list. With
`learned = true`, when two or more entries are available pitcrew chooses among them from the ledger:
for each CLI and model at that role it counts the attempts whose checks passed and failed, draws a
plausible pass rate from that record (Thompson sampling, so entries with little history still get
tried), and divides by the tokens the entry usually spends. The choice is written to the log as
`learned_pick`. Turn it on only after the ledger has some history; it has not been measured against
the plain order yet.

Each merged card is also remembered in `.pitcrew/brain/recipes/<kind>.jsonl` (who did it, at what
difficulty, with how many tokens, in which files). With `[brain] bundle = true`, once five cards of a
kind have merged, a worker's bundle gains one line such as "Similar cards were done by codex:small
touching src/api, tests."

## How long `job_wait` blocks

```toml
[mcp]
wait_s = 50   # 1 to 300
```

`job_wait` holds a call open at most this long, so a hub with a short tool timeout isn't cut off.
See [Codex CLI](hub-codex.md) and [Antigravity CLI](hub-antigravity.md).

## Several accounts of one CLI

If you hold more than one account of the same CLI, for example two Google
accounts for Antigravity, you can give each its own runner. Each runner is a
separate worker with its own sign-in, its own parallel limit and its own usage
window, so one account running out of room does not slow the other.

```toml
[runners.agy-work]
enabled = true
driver = "agy"            # run it with pitcrew's Antigravity support
path = "/path/to/agy"    # only if agy isn't on PATH
max_parallel = 2
env = { HOME = "/home/me/agy-work" }        # USERPROFILE on Windows

[runners.agy-home]
enabled = true
driver = "agy"
path = "/path/to/agy"
max_parallel = 2
env = { HOME = "/home/me/agy-home" }

[org.sde]
kind = "engineer"
staff = ["agy-work:flash", "agy-home:flash"]
reports_to = "lead"
```

- `env` holds plain settings, such as the folder where one account's sign-in
  lives. Names that look like secrets (`KEY`, `TOKEN`, `SECRET`, `PASSWORD`,
  `AUTH`) and `PATH` are refused. pitcrew never reads or copies a login; you sign
  in to each account with the CLI itself, in its own profile folder.
- `agy` keeps its sign-in under your home folder, so a second account needs another one: set
  `USERPROFILE` on Windows, `HOME` elsewhere (seen with agy 1.6.1: an empty folder reports "not
  signed in" while your own stays signed in). Sign it in once yourself. In PowerShell:

  ```powershell
  $env:USERPROFILE = "C:\agy-work"; agy login
  ```

  Close that terminal afterwards, then run `agy login --status` in a new one to confirm your first
  account is unchanged. A moved home folder also moves what your tools read from it, such as git's
  settings, so set what your checks need in the same `env` (for Rust, `CARGO_HOME` and
  `RUSTUP_HOME`).
- A card goes to the first account in the staff list that has room in its window.
  Accounts are chosen **when a job starts**. A job that hits a limit pauses and
  resumes on **the same account**; it is never moved to another one.
- Two runners with the same command and the same `env` are one account.
  `pitcrew doctor` warns about this.
- `driver` can be `agy`, `codex` or `claude`. For Codex set `CODEX_HOME` in `env`, and for Claude
  Code `CLAUDE_CONFIG_DIR`, to a folder per account. A runner with another CLI can still be a
  custom runner whose `command` speaks the [line protocol](adding-a-cli.md).

Check the provider's terms before you spread work across accounts. Using
accounts you own, each for its own work, is yours to decide. Using several to get
around a usage limit may break the terms and could get the accounts suspended.

### Without Claude: ChatGPT as the hub, Antigravity accounts as workers

Claude is never required. Claude Code is a worker only if you turn it on, and any
of the three CLIs can be the hub. A setup with ChatGPT's Codex CLI as the hub and
two Antigravity accounts as workers looks like this:

```toml
hub = "codex"

[runners.agy-work]
enabled = true
driver = "agy"
path = "/path/to/agy"

[runners.agy-home]
enabled = true
driver = "agy"
path = "/path/to/agy"
env = { HOME = "/home/me/agy-home" }

[org.cto]
kind = "principal"
staff = ["codex:big"]

[org.lead]
kind = "lead"
staff = ["codex:mid"]

[org.sde]
kind = "engineer"
staff = ["agy-work:flash", "agy-home:flash"]
reports_to = "lead"
```

Run `pitcrew init --hub codex`, then connect the hub with
`codex mcp add pitcrew -- pitcrew mcp`. Accounts of one vendor count as one
vendor when approvals are checked, so if the lead is also an Antigravity
account, pitcrew warns that its approval is not an independent check and those
changes wait for you.

## Notifications (off by default)

pitcrew can run a program of your choice when something needs you. It runs the
program itself, without a shell, and sends nothing over the network.

```toml
[notify]
command = ["notify-send", "pitcrew"]      # Linux; see below for others
on = ["review", "failed", "paused", "recovered"]   # the default
```

The message reaches the program in an environment variable, not as a
command-line argument: `PITCREW_MESSAGE` (also `PITCREW_EVENT`, `PITCREW_JOB`,
`PITCREW_CARD` and `PITCREW_CLI`). Most notifiers want it as an argument, so use a
small wrapper, for example:

- **Windows:** `command = ["powershell", "-NoProfile", "-Command", "msg * $env:PITCREW_MESSAGE"]`
- **macOS:** `command = ["osascript", "-e", "display notification (system attribute \"PITCREW_MESSAGE\") with title \"pitcrew\""]`
- **Linux:** `command = ["sh", "-c", "notify-send pitcrew \"$PITCREW_MESSAGE\""]`

Events: `review` (a high-risk change waits for you), `done` (any other finished
build), `failed`, `paused` (a usage limit), `recovered` (a job continues after a
stop) and `merged`. The program is stopped after ten seconds. If it can't be
found or fails, nothing else changes. The dashboard also puts a count in the tab
title and, if you press "Notify me" there and allow it, shows a desktop notice
when a change starts waiting.

## The dashboard: review, usage and undo

- **Review:** each waiting change has a **Diff** button that shows what git sees,
  as plain text, before you press Merge. A merged change keeps its diff too.
- **Usage:** the page shows each CLI's usage window (used, estimated allowance,
  time to reset) and the attempts and tokens of the last 24 hours. Amounts are
  tokens, not money.
- **Undo:** a merged change has an **Undo** button, the same as `pitcrew undo`.

## Dashboard settings

The dashboard has four views: **Now** (what needs you, what is running, what just happened), **Work** (the build map and every job, with filters), **Insights** (usage windows and per-worker numbers) and **Setup** (settings, skills and the organisation).

You change how it looks and behaves under **Setup, Dashboard settings**. The choices are saved in `.pitcrew/dashboard.json`, which stays on your computer and is never committed. It is separate from `pitcrew.toml`, so saving it does not cancel your charter approval.

| Setting | Values | Default |
|---|---|---|
| `start_view` | `now`, `work`, `insights`, `setup` | `now` |
| `theme` | `system`, `light`, `dark` | `system` |
| `density` | `comfortable`, `compact` | `comfortable` |
| `refresh_seconds` | 2 to 60 | 3 |
| `history_limit` | 10 to 500 jobs shown | 50 |
| `panels` | an ordered list of `needs_you`, `terminals`, `activity` for the Now view | all three |
| `notify_waiting`, `notify_failed`, `notify_paused` | true or false | true, true, false |

A file that is broken or has a value out of range is ignored, the defaults apply, and the page shows a banner saying why. Delete the file to go back to the defaults.

## Presets: reuse your setup

A preset is a named copy of the parts of your setup that are not tied to one project or one machine. Save one from a project you like, then start the next project from it.

```console
$ pitcrew preset save my-factory --description "Node services, Gemini workers"
$ pitcrew preset list
$ pitcrew preset show my-factory        # what it contains, including the verify commands
$ cd ../next-project
$ pitcrew preset apply my-factory       # previews only; nothing is written
$ pitcrew preset apply my-factory --yes # writes it
$ pitcrew charter approve               # you approve it again; apply never does
```

**What a preset keeps:** your `pitcrew.toml` (org chart, verify commands, autonomy levels, runner limits and skill targets, comments included), your skills, `conventions.md` and `charter.md` from the brain, and your dashboard settings.

**What it never keeps:** runner paths, runner environment settings and runner commands, cards, decisions, notes, job history, sign-ins and tokens. Set a runner path per machine, in each project.

**Where presets live:** in a `presets` folder inside your pitcrew config folder: `%APPDATA%\\pitcrew` on Windows, `$XDG_CONFIG_HOME/pitcrew` or `~/.config/pitcrew` elsewhere. Set `PITCREW_HOME` to put them somewhere else. They stay on your computer.

**Applying is deliberate.** A preset's verify commands run on your computer without a sandbox, so `apply` shows every command first and writes nothing until you pass `--yes`. It refuses to overwrite an existing `pitcrew.toml` unless you pass `--replace`, which keeps the old file as `pitcrew.toml.bak`. The new `pitcrew.toml` cancels your charter approval, and only you can approve it again. Saving a preset from a `pitcrew.toml` that pitcrew itself rejects is refused.

The dashboard's **Setup** view lists your presets, shows what each contains, and saves or deletes them. It can't apply one, because applying rewrites `pitcrew.toml`.

## Antigravity (`agy`) as a worker

Antigravity is a built-in worker. If `agy` isn't on PATH (on Windows it installs
to `%LOCALAPPDATA%\agy\bin\agy.exe`), tell pitcrew where it is:

```toml
[runners.agy]
path = "C:/Users/you/AppData/Local/agy/bin/agy.exe"
```

pitcrew runs `agy --print` with `--output-format stream-json`, in plan mode for
read-only work and `accept-edits` for builds. It resumes a paused job with
`--conversation <id>`. Name a model in your org chart, for example
`staff = ["agy:gemini-4-hydrogen-low"]`; `agy models` lists the ids. A wrong id
fails the job and shows the list. Run `pitcrew doctor` to check the sign-in; to sign in, run
`agy login` yourself, since pitcrew never touches your login. A task too long for a
command line is passed as a file. `agy`'s output format was recorded from version 1.6.1;
lines pitcrew doesn't know are kept as raw events, and a run that ends without a result
is reported as a failure.

## Codex as a worker

Codex is on by default. Sign in yourself with `codex login`, then check with `pitcrew doctor`.
pitcrew runs `codex exec --json` with the `workspace-write` sandbox (`read-only` for reviews), and
sends the task on standard input. On Windows it also turns on Codex's `unelevated` sandbox, because
without one Codex can only read.

> The output format follows Codex 0.178.0's published event types. It has **not** yet been checked
> against a signed-in run, so treat the first cards as a test. Turn it off with
> `[runners.codex] enabled = false`.

## Claude Code as a worker (off by default)

```toml
[runners.claude]
enabled = true
```

pitcrew runs your own installed `claude -p`, signed in by you. A worker may edit files, run
the card's check commands, and run what Claude Code itself allows without asking inside the folder
(simple file commands and read-only git). Your personal settings, hooks and MCP servers are not
loaded; the project's `.claude/settings.json` is, except in reviews, which load no
settings or hooks at all.

Anthropic [allows](https://code.claude.com/docs/en/legal-and-compliance) running the unmodified
binary with your own subscription, but its usage limits assume ordinary, individual use. Many
unattended runs may not count as that; read the terms before you lean on it. API keys in your
environment are not passed to the worker.

## Calibration: measure what your models cost

```console
$ pitcrew calibrate overhead   # runs an empty task on each worker; uses a little allowance
$ pitcrew calibrate show       # startup costs and fitted weights
$ pitcrew calibrate export     # the numbers as JSON, without repository data or prompts
```

pitcrew reads each CLI's usage meter before and after a job (`agy usage`; the reading Claude Code
sends during a run) and fits a weight per model by least squares. Cached input counts 0.1 and
output 5 against a new input token. A weight from few or scattered samples is marked **low
confidence**; believe nothing from a handful of jobs. Codex reports no meter in `exec` mode, so its
limits are only estimated from limit hits. Claude Code's meter moves in steps of 1%.

Nothing is sent anywhere. `export` prints to your terminal and you decide what to do with it.

## Warm sessions and learning bundles (off by default)

```toml
[brain]
bundle = true
warm_sessions = true
max_cards_per_session = 5
max_session_tokens = 120000
```

With `warm_sessions`, the first try of a card may continue the session of an earlier card with the
same worker, model, role and epic, which saves the cost of starting up. A session is dropped when a
card fails, after `max_cards_per_session` cards or `max_session_tokens` tokens, and when
`pitcrew mcp` stops. If you have run `pitcrew calibrate overhead` and starting cold costs less than
a quarter of a card, pitcrew starts cold. A resumed session remembers the earlier card's folder; the
worker is told to stay in its own, so try this before you rely on it.

With `bundle`, files that merged cards needed beyond the ones they named are suggested to later
cards in the same folders, and fade if unused. pitcrew also records how much each worker read
outside what it was given (for Claude Code and Antigravity; Codex reads through shell commands).

## Experiments: test a claim on your own work

```console
$ pitcrew experiment new bundles --hypothesis "the context bundle saves tokens"
$ pitcrew experiment status
```

Turn on `[brain] bundle`, then work as usual. A small share of low and medium risk cards (10% by
default, never background work) is done without the bundle and without a warm session, and merged
through the same checks. Cards are compared in pairs of the same worker, kind, difficulty and size,
with a sequential test, so looking often doesn't make a false result more likely. The file in
`.pitcrew/experiments/` is fixed once the first card is assigned; change it and it is ignored.

Expect to need dozens of control cards, which at a 10% share means hundreds of cards.

## Terminals on the dashboard (off by default)

```console
$ pitcrew dashboard --terminals
```

Adds a page where you can use `claude`, `codex` or `agy` in their own terminals, in the project
folder, signed in as you. Nothing else can be started from it, and pitcrew keeps none of what you
type. It listens on this computer only, and needs the token in the address and a request from the
page itself. **Anyone who has that address can type into your CLIs**, so don't share it.

The CLI runs unmodified and shows its own sign-in. Anthropic allows that; whether each vendor's
terms cover a terminal hosted in another tool's page has not been confirmed with them.

## `pitcrew run`: one goal, all your CLIs

```console
$ pitcrew run "add a /health endpoint with tests"
```

This needs no hub session. pitcrew asks one CLI (your `hub`, or `--plan-with`) to split the goal
into cards, then hands them out. Cards that don't depend on each other or share files run at the same
time, spread over every CLI that is signed in, the planner included. A CLI from another vendor reviews
each change (a reviewer that gives no answer is asked twice, then the change goes on without it, marked
"not reviewed") and it is merged into your branch; `pitcrew undo <job>` takes one back out.

A card moves to another CLI when its CLI is signed out, missing, at a usage limit, or when its change
fails the checks or is rejected. With nobody else left, a card at a limit waits for the reset.

| Option | What it does |
|---|---|
| `--with claude,agy` | Use only these CLIs |
| `--plan-with codex` | Who plans |
| `--model agy=MODEL` | A model for one CLI; can be repeated |
| `--plan-only` | Show the plan and stop |
| `--no-review` | Merge without a second CLI's review |
| `--yes` | Don't ask about high-risk changes |
| `--full` | Workers run with no permission checks or sandbox |

You are asked before a high-risk change is merged (dependencies, CI, protected paths), and before a
medium-risk one that no other vendor could review. `--yes` turns that off. Checks run only commands
listed in `[verify] allow`.

## Full access

```toml
[permissions]
default = "full"
allow_full = true
```

Workers then run any command without asking: Codex with `danger-full-access`, Claude Code with
`bypassPermissions` and `agy` with `--dangerously-skip-permissions`. A worktree does not contain
them; they can reach everything you can. Reviews stay read-only.
