# pitcrew

**Run Claude Code, Codex and Antigravity as one team.** pitcrew is an open-source Rust tool that
lets one AI coding CLI plan a project while your other CLIs build it in parallel, each in its own
git worktree, on your own computer, with every step logged and every risky change left for you.

[![CI](https://github.com/divy042000/pitcrew/actions/workflows/ci.yml/badge.svg)](https://github.com/divy042000/pitcrew/actions/workflows/ci.yml)
[![Licence: MIT OR Apache-2.0](https://img.shields.io/badge/licence-MIT%20OR%20Apache--2.0-blue)](#what-licence-does-pitcrew-use)
![Rust](https://img.shields.io/badge/rust-1.90%2B-orange)
![Local only, no telemetry](https://img.shields.io/badge/local%20only-no%20telemetry-green)

**Jump to:** [See it work](#see-it-work) · [Try it](#try-it-in-five-minutes) · [What you get](#what-you-get) · [How it works](#how-does-pitcrew-work) · [FAQ](#does-pitcrew-need-api-keys) · [Docs map](#where-to-find-things) · [Roadmap](#what-is-on-the-pitcrew-roadmap) · [Contribute](#how-can-i-contribute-to-pitcrew)

> **Status: early development (December 2026), no release yet.** Antigravity (`agy`) works as a
> built-in worker and has been run end to end on Gemini models. Codex and Claude Code workers are
> built in but newer and less tested. You can build pitcrew from source today.

## One goal, all your CLIs

```console
$ pitcrew run "add a /health endpoint with tests"
```

One CLI splits the goal into cards, all your signed-in CLIs build them in parallel, another vendor
reviews each change, and it is merged. If one CLI is signed out, at its limit or failing, its card
goes to another. See [Configuration](docs/src/configuration.md#pitcrew-run-one-goal-all-your-clis).

## See it work

A real run: a hub hands one small card to Antigravity (Gemini Hydrogen) over MCP.

```text
hub     card_create  "Add shout()"   acceptance: npm test
hub     delegate     card C-0001 -> agy (gemini-4-hydrogen-low)
agy     works in its own worktree  .pitcrew/worktrees/C-0001-1
pitcrew runs the card's check: npm test -> ok     risk: low     27 s after the hand-off
hub     job_apply    merged   (a high-risk change would wait for you: pitcrew apply <job>)
you     pitcrew undo <job>   takes it back out with one revert commit
```

Three cards at once on three Antigravity slots, as the dashboard shows them:

```text
agy  3/3   #1 B-1 by claude-code 14s | #2 B-2 by claude-code 14s | #3 B-3 by claude-code 14s
```

Measured on five small coding tasks with Gemini Hydrogen (low): all five passed with and without
pitcrew, and pitcrew added about 1.6 seconds and 2% more tokens per task. Three cards took 64
seconds on one slot, 42 on two and 30 on three. This is a small sample on a small project, so
read it as "no visible cost", not as proof of savings.

## Try it in five minutes

**Fastest way: `pitcrew demo`.** It needs only git and a signed-in Antigravity (`agy`). It makes a
throwaway project, gives one real card to Antigravity, and opens the dashboard so you can watch the
job run. Nothing merges until you say so, and it needs no hub and no setup.

```console
$ pitcrew demo                      # add --model <id> to pick a model, --no-open to skip the browser
```

After the first release this is one line with no Rust: `npx @divy042000/pitcrew demo`, or
`curl … | sh && pitcrew demo` (see [install](docs/src/install.md)).

**To set up a real project**, you need git, a Rust toolchain and one signed-in AI CLI. There is no
release yet, so build from source:

```console
$ git clone https://github.com/divy042000/pitcrew.git
$ cargo install --path pitcrew/crates/pitcrew
$ cd your-project            # a git repository with at least one commit
$ pitcrew init --hub claude  # or codex, or agy
$ pitcrew doctor             # checks git, the configuration and each CLI
$ claude mcp add pitcrew -- pitcrew mcp      # connect your hub (Codex: codex mcp add …)
$ pitcrew dashboard          # jobs, diffs, terminals, skills, one page on your computer
```

Then ask your hub for something small and checkable. The [quickstart](docs/src/quickstart.md)
walks through it.

## What you get

| | |
|---|---|
| **A terminal board** | See which task each Antigravity slot is working on, who asked for it and for how long. |
| **Review that can't be skipped** | A different vendor reviews each change. High-risk changes (dependencies, CI, protected paths) only you can merge. |
| **Undo** | `pitcrew undo <job>` reverts a merged change with a new commit. |
| **Usage-aware scheduling** | Jobs pause at a usage limit and resume on the same CLI and account. Work never silently moves to another CLI. |
| **A shared brain** | One project memory, one set of conventions for `CLAUDE.md`, `AGENTS.md` and `GEMINI.md`, and skills you manage once from the dashboard. |
| **Presets** | Save your setup once (org chart, verify commands, skills, conventions) and start the next project from it with `pitcrew preset apply`. It previews first and never approves your charter. |
| **Several accounts** | Run several Antigravity accounts side by side, each with its own usage window. |
| **Crash resume** | If pitcrew stops mid-job, the job continues on the same CLI. |
| **Notifications** | Run your own program when a change needs review, fails or pauses. Nothing leaves your computer. |
| **No keys, no telemetry** | It starts the official CLIs you already signed in to, and never reads their logins. |

## Where to find things

| You want to | Go to |
|---|---|
| Get started | [Quickstart](docs/src/quickstart.md) · [Install](docs/src/install.md) |
| Pick your hub | [Claude Code](docs/src/hub-claude-code.md) · [Codex](docs/src/hub-codex.md) · [Antigravity](docs/src/hub-antigravity.md) |
| Change settings | [Configuration](docs/src/configuration.md) |
| Understand the ideas | [Concepts](docs/src/concepts.md) · [FAQ](docs/src/faq.md) |
| See the hub and worker tools | [MCP tool reference](docs/src/mcp-tools.md) |
| Fix a problem | [Troubleshooting](docs/src/troubleshooting.md) |
| Check the rules | [Vendor terms and safety](docs/src/terms-and-safety.md) |
| Add your own CLI | [Adding a CLI](docs/src/adding-a-cli.md) |
| Give an AI assistant the whole project | [llms.txt](llms.txt) · [llms-full.txt](llms-full.txt) |

## Quick facts

| | |
|---|---|
| **What it is** | A coordinator (harness) for AI coding command-line tools |
| **Works with** | Claude Code, Codex CLI and Antigravity CLI |
| **How it connects** | Runs as an MCP (Model Context Protocol) server |
| **Written in** | Rust, shipped as a single binary |
| **Runs on** | The developer's own computer: Windows, Linux and macOS |
| **Licence** | MIT OR Apache-2.0 |
| **Status** | Early development, no release yet; Antigravity is the best-tested worker |
| **Repository** | https://github.com/divy042000/pitcrew |

## Spoken summary (about 30 seconds)

pitcrew is an open-source tool, written in Rust, for developers who use more than one AI coding
assistant. You pick one assistant, such as Claude Code, Codex or Antigravity, and talk to it as
usual. That assistant writes the plan and splits it into small tasks. pitcrew then hands those
tasks to your other assistants, which work on them at the same time, each in its own copy of
the project. A different assistant reviews each result before it's merged. Every step is
logged. The goal is to get more done with the subscriptions you already pay for, and to use
the expensive models only where they matter. pitcrew is in early development: Antigravity works as
a worker today, Codex and Claude Code workers are newer, and there is no release yet.

---

## What is pitcrew?

pitcrew is a coordinator for AI coding command-line tools (CLIs). It connects the CLIs a
developer already has, such as Claude Code, Codex CLI and Antigravity CLI, so they work as one
team instead of one at a time. One CLI plans and reviews. The others write code in parallel.

The name comes from a racing pit crew: one crew chief directs, and several specialists work on
the car at the same time.

## Who is pitcrew for?

pitcrew is for developers who pay for two or more AI coding tools and work on projects large
enough to split into many tasks. It suits solo developers and small teams who want more done
per day without buying more subscriptions.

## What problem does pitcrew solve?

pitcrew solves three problems that come up when using several AI coding tools:

1. **Usage limits stop work.** Each subscription has its own limits. When one tool runs out,
   work usually stops. pitcrew pauses a running job and resumes it on the same tool when the
   limit resets, and sends new cards to a tool that still has room.
2. **Expensive models do cheap work.** Developers often use their strongest model for every
   task. pitcrew keeps the strongest model for planning and review, and sends routine tasks to
   cheaper models.
3. **Nothing is shared or recorded.** Each tool has its own memory and history. pitcrew gives
   all of them one shared project memory and one log of everything that happened.

## How does pitcrew work?

pitcrew works in five steps:

1. **Plan.** The developer describes an idea to their chosen CLI, called the **hub**. The hub
   writes a product requirements document (PRD) and splits it into small **task cards**.
2. **Hand off.** The hub asks pitcrew to delegate each card. pitcrew starts another CLI, called
   a **worker**, in the background, in a separate copy of the project (a git worktree).
3. **Check.** When a worker finishes, pitcrew runs the card's tests and gives the hub a short
   report: what changed, and whether the tests passed.
4. **Review.** A CLI from a different vendor reviews the change. For example, if Codex wrote
   the code, Claude Code or Antigravity reviews it.
5. **Merge or retry.** Approved work is merged into the project. Rejected work goes back to the
   worker with a list of problems to fix.

In a diagram:

```
You ──idea──▶ Hub CLI, your choice (plans, reviews, merges)
              Claude Code | Codex CLI | Antigravity CLI
                 │  MCP tools
                 ▼
            pitcrew (one Rust binary, runs as an MCP server)
             ├─ brain     shared project memory, searchable by every CLI
             ├─ jobs      each card runs in its own git worktree
             ├─ router    picks a CLI and model by difficulty and remaining usage
             └─ runners ──▶ the other CLIs, run in the background with your own login
```

## What is the hub?

The hub is the AI coding CLI the developer talks to directly. The developer chooses it:
Claude Code, Codex CLI or Antigravity CLI. The hub plans the work, writes the task cards,
reviews results and merges approved changes. pitcrew never controls the hub; the developer
uses it interactively, as usual.

## What is a worker?

A worker is a CLI that pitcrew runs in the background to complete one task card. By default,
the workers are the two CLIs that aren't the hub. Workers run at the same time, each in its own
git worktree, so they never edit the same files at once.

## What is a task card?

A task card is one small, self-contained piece of work. Each card lists:

- the goal,
- the files in scope,
- the tests or commands that must pass,
- links to background in the shared memory,
- a difficulty level: trivial, routine, hard or architectural,
- any cards that must be finished first.

A card is done when its tests pass and a reviewer approves it.

## What is the brain?

The brain is pitcrew's shared project memory. It's a folder in the project that holds the PRD,
the task cards, design decisions and coding conventions. Every CLI can read and search it, so
all of them follow the same plan and rules without the developer repeating them.

## How does pitcrew save money and usage?

pitcrew saves money and usage in four ways:

1. **Right model for the job.** The strongest, most expensive model only plans and reviews.
   Easy cards go to cheaper models.
2. **Spread across subscriptions.** Work is shared across all the developer's subscriptions,
   each with its own usage limits, instead of using up one.
3. **Pause and resume.** When one CLI reaches its usage limit, pitcrew pauses its job and
   resumes it on the same CLI, and the same account, when the limit resets. New cards that have
   not started can go to another CLI.
4. **Smaller context.** Each worker gets one small card and searches the brain for what it
   needs, and the hub gets short reports instead of full transcripts. Both use fewer tokens.

## Which AI coding tools does pitcrew support?

| CLI | As hub | As worker |
|---|---|---|
| Claude Code | Planned for v0.1 | Built in, opt-in and off by default |
| Codex CLI | Hub setup is documented; not run against a real Codex yet | Built in; not yet run against a signed-in Codex |
| Antigravity CLI | Hub setup is documented; not run as a hub yet | Built in, and run on real Gemini models |

More CLIs and local models (through Ollama) may be added later.

## Does pitcrew need API keys?

No. pitcrew is designed to work with the subscriptions a developer already has, through the
official CLIs they've installed and signed in to. Support for API keys, for teams and CI, is
planned for later.

## Does pitcrew access my login or credentials?

No. pitcrew never reads, copies, stores or forwards any CLI's login or credentials. It only
starts the official CLIs, which are already signed in as the developer.

## Is using pitcrew allowed under the AI vendors' terms?

pitcrew is designed to stay within the vendors' rules: it runs only on the developer's own
computer, uses only documented features of each CLI, and never shares a subscription with
anyone else. Vendors' terms change, though, and each developer is responsible for checking the
terms of their own plans. This matters most when using a subscription CLI as a background
worker. That's why Claude Code as a worker is off by default.

## Can pitcrew share one subscription between several people?

No. pitcrew is for personal use on the subscription owner's own computer. Using it to serve
other people's requests through one subscription would break the vendors' terms, and pitcrew
is not designed for that.

## How is pitcrew different from other agent orchestrators?

Several open-source projects run multiple AI coding CLIs side by side. pitcrew focuses on the
following combination:

- **The developer chooses the hub.** Any of the supported CLIs can be the planner.
- **Cross-vendor review.** Work is always checked by a different vendor's model.
- **Usage-aware routing.** Tasks go to a CLI based on difficulty and remaining usage; a running
  job that hits a limit pauses and resumes on the same CLI.
- **A shared brain.** One searchable project memory for every CLI.
- **A full audit log.** Every step is recorded and tied to a git commit.

## What is pitcrew built with?

pitcrew is built with Rust, the Model Context Protocol (MCP), git worktrees and SQLite. It
ships as a single binary.

## What is the current status of pitcrew?

pitcrew is in early development as of December 2026. The task card format, configuration, job
engine, git worktree handling, hub tools, setup commands, risk rating, usage-limit pausing and a
local dashboard are built. Antigravity runs as a real worker; Codex and Claude workers are not
built. There is no release.

## What commands does pitcrew have?

These commands exist in the code today. None can be installed until there is a release.

| Command | What it does |
|---|---|
| `pitcrew init` | Sets up pitcrew in a git repository and prints the one command that connects your hub. |
| `pitcrew doctor` | Checks git, the configuration and each CLI, with a fix for every problem. |
| `pitcrew status` | Lists jobs. |
| `pitcrew stats` | Shows how each worker has done: pass rate and tokens per accepted task. |
| `pitcrew inbox` | Lists changes waiting for your approval. |
| `pitcrew apply <job>` | Merges one job's change into your branch. High-risk changes can only be merged this way. |
| `pitcrew undo <job>` | Takes a merged change back out of your branch with a new commit. Only you can run it. |
| `pitcrew digest` | Shows what needs you and what happened lately. |
| `pitcrew autonomy`, `flag`, `charter` | Show which kinds of work may merge by themselves, mark a merged change as wrong, and approve what agents may do on their own. |
| `pitcrew sync-instructions` | Writes the shared conventions into `CLAUDE.md`, `AGENTS.md` and `GEMINI.md`. |
| `pitcrew unpause <epic>` | Lets an epic that failed too often start work again. |
| `pitcrew schema <name>` | Prints the JSON Schema of a pitcrew file format, such as `card`. |
| `pitcrew pause` and `pitcrew resume` | Stop new jobs from starting, and let them start again. |
| `pitcrew dashboard` | Opens a page on your own computer with jobs, results and the org chart, where you can merge, reject and pause. |
| `pitcrew logs`, `config check`, `gc` | Print the run log, check `pitcrew.toml`, and remove old worktrees. |
| `pitcrew mcp` | Serves the hub tools; your hub CLI runs this. |

## How do I install pitcrew?

There is no release yet, so until the first release, the way in is building from source with `cargo` (see [Try it in five minutes](#try-it-in-five-minutes) or [docs/src/install.md](docs/src/install.md)).

### After the first release

Once a release exists at <https://github.com/divy042000/pitcrew/releases>, every installer downloads the prebuilt binary from the GitHub release and pitcrew never needs Rust after that:

- **macOS and Linux:**
  ```console
  $ curl --proto '=https' --tlsv1.2 -LsSf https://github.com/divy042000/pitcrew/releases/latest/download/pitcrew-installer.sh | sh
  ```
- **Windows PowerShell:**
  ```powershell
  powershell -ExecutionPolicy Bypass -c "irm https://github.com/divy042000/pitcrew/releases/latest/download/pitcrew-installer.ps1 | iex"
  ```
- **npm** (scoped `@divy042000/pitcrew` because the plain npm name `pitcrew` belongs to another project):
  ```console
  $ npm install -g @divy042000/pitcrew
  $ npx @divy042000/pitcrew init
  ```
- **Prebuilt archives:** `pitcrew-<target>.tar.xz` (`pitcrew-x86_64-pc-windows-msvc.zip` on Windows) for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-unknown-linux-gnu`, and `x86_64-unknown-linux-gnu`, plus `pitcrew-installer.sh`, `pitcrew-installer.ps1`, and `pitcrew-npm-package.tar.gz`.

## What is on the pitcrew roadmap?

| Version | What it adds |
|---|---|
| **v0.1** | Claude Code hands a task card to Codex and gets back a summary, a diff and test results. |
| **v0.2** | Antigravity as a worker, parallel jobs, cross-vendor review, retries with feedback, and Codex or Antigravity as the hub. |
| **v0.3** | The shared brain, with full-text search for every CLI. |
| **v0.4** | Usage tracking per CLI, routing by task difficulty, and pausing at usage limits. |
| **Later** | A learned router, local models, API-key support for teams, and a local web view. |

## How can I contribute to pitcrew?

pitcrew is early. Ideas, use cases and feedback are welcome as
[GitHub issues](https://github.com/divy042000/pitcrew/issues).

## What licence does pitcrew use?

pitcrew is dual-licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), as is common for Rust
projects. See [CONTRIBUTING.md](CONTRIBUTING.md) to get involved.

---

## Glossary

- **AI coding CLI:** an AI assistant used from the terminal that can read and edit code, for
  example Claude Code, Codex CLI or Antigravity CLI.
- **Hub:** the CLI the developer talks to. It plans, reviews and merges.
- **Worker:** a CLI pitcrew runs in the background to complete one task card.
- **Task card:** one small piece of work with a goal, files, tests and a difficulty level.
- **Brain:** the shared project memory every CLI can read and search.
- **MCP (Model Context Protocol):** an open standard that lets AI tools call outside tools.
  pitcrew uses it to give the hub its delegation tools.
- **Git worktree:** a separate working copy of the same git repository, so parallel jobs don't
  collide.
- **PRD (product requirements document):** a document describing what to build and why.
- **Pause and resume:** when a CLI reaches its usage limit, its running job pauses and continues on the same CLI when the limit resets. pitcrew never moves started work to another CLI.
