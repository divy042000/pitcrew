# pitcrew

**One AI coding CLI plans the work. The others build it, in parallel, on your own machine.**

> **Status: design stage.** Nothing is built yet. This README describes what pitcrew will be.
> The task-by-task plan is in [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md).

---

## The idea

Many developers pay for more than one AI coding tool, such as Claude Code, Codex CLI and
Antigravity CLI. Each has its own strengths, its own models and its own usage limits. Most of
the time you use one at a time, and when it hits its limit, you stop.

pitcrew turns them into one team, like a pit crew in a race:

- **You** talk to one CLI of your choice. That's the **hub** (the crew chief).
- The hub writes the plan and splits it into small **task cards**.
- pitcrew hands the cards to the **other CLIs** (the crew), which work on them at the same time
  in the background.
- Results come back as short reports. A different AI reviews the work, and the hub merges it.
- **Everything is logged:** who did what, how long it took, and how much usage it cost.

## How it works

```
You ──idea──▶ Hub CLI, your choice (plans, reviews, merges)
              Claude Code | Codex CLI | Antigravity CLI
                 │  MCP tools
                 ▼
            pitcrew (one Rust binary, runs as an MCP server)
             ├─ brain     shared notes, plan and decisions, searchable by every CLI
             ├─ jobs      each card runs in its own git worktree
             ├─ router    picks a CLI and model by difficulty and remaining usage
             └─ runners ──▶ the other CLIs, run headless with your own login
```

1. **Plan.** You describe your idea to the hub. Its strongest model writes a PRD and breaks it
   into task cards: goal, files in scope, tests that must pass, and how hard it is.
2. **Hand off.** The hub calls pitcrew's `delegate` tool. pitcrew starts a worker CLI in a
   fresh git worktree, so parallel jobs never collide.
3. **Check.** When the worker finishes, pitcrew runs the card's tests and returns a short
   summary: what changed and whether the tests passed. Not the whole transcript, so the hub's
   context and limits last longer.
4. **Review.** A different vendor reviews the change. If Codex wrote it, Claude or Antigravity
   checks it.
5. **Merge or retry.** Approved work is merged. Rejected work goes back to the worker with the
   problems listed.

## Why

- **Lower cost.** The expensive model only plans and reviews. Routine cards go to cheaper
  models.
- **More done per day.** Work is spread across several subscriptions and usage windows, and
  runs in parallel. When one CLI hits its limit, pitcrew moves the work to another.
- **Fewer tokens per task.** Each worker gets one small card and searches the shared brain for
  context, instead of reading the whole project.
- **A full audit trail.** Every step is logged and tied to a git commit.

## Ground rules

pitcrew is built around these rules, and they won't change:

1. **It never touches your logins.** pitcrew doesn't read, copy, store or forward any CLI's
   credentials. It only starts the official CLIs you installed and signed in to yourself.
2. **Local and personal.** It runs on your machine, for you. It's not a way to share a
   subscription or serve other people's requests through one, which would break the vendors'
   terms.
3. **Documented interfaces only.** pitcrew uses each CLI's official headless mode and MCP
   support. No reverse-engineered APIs.
4. **Safe by default.** Jobs start with limited permissions in their own worktree. Full access
   needs an explicit setting.

Each vendor's terms are your responsibility. Check them for your plan, especially before using
a subscription CLI as a background worker.

## Supported CLIs

| CLI | As hub | As worker |
|---|---|---|
| Claude Code | v0.1 | opt-in (off by default, pending a terms check) |
| Codex CLI | v0.2 | v0.1 |
| Antigravity CLI | v0.2 | v0.2 |

## Roadmap

| Version | What you get |
|---|---|
| **v0.1** | Claude Code hands a card to Codex and gets back a summary, diff and test results. |
| **v0.2** | Antigravity as a worker, parallel jobs, cross-vendor review, retry with feedback, Codex or Antigravity as the hub. |
| **v0.3** | The shared brain: PRD, cards, decisions and conventions, with full-text search for every CLI. |
| **v0.4** | Usage tracking per CLI, routing by task difficulty, automatic failover when a CLI hits its limit. |
| Later | A learned router, local models (Ollama), API-key runners for teams, a local web view. |

## Built with

Rust, MCP (the Model Context Protocol), git worktrees and SQLite. pitcrew ships as one binary.
Windows, Linux and macOS are all targets, with Windows and Linux tested in CI.

## Contributing

It's early. Ideas, use cases and feedback are welcome in
[Issues](https://github.com/divy042000/pitcrew/issues).

## License

Planned: MIT OR Apache-2.0 (dual-licensed, as is common for Rust projects). The licence files
come with the first code commit.
