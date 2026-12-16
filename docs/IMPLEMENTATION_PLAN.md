# pitcrew — implementation plan

*Name chosen 2026-12-16. Draft plan.*

This plan is written for a coding agent working **one task at a time, in order**. Each task is
one commit (or PR) with its files, required behaviour and a definition of done (DoD).

**Global DoD for every task:** `cargo fmt --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and
`cargo doc --workspace --no-deps` pass **on Windows and Linux**; new public items have doc
comments; `CHANGELOG.md` has a line under `[Unreleased]`; one Conventional Commit.

If a spec is ambiguous, choose the simplest behaviour that keeps the hard rules (section 0.3),
write the decision in a doc comment, and continue.

---

## 0. Product summary

### 0.1 What it is

The user picks one CLI as their **hub**: Claude Code, Codex CLI or Antigravity CLI. They work
in it interactively as usual. The hub (on its strongest model) acts as product manager: it
writes a PRD and splits it into small **task cards**, all stored in a shared **brain**. Through
pitcrew's tools, the hub hands the cards to the **other two CLIs** (the workers), which do the
work headless, each in its own git worktree, at the same time. Results come back as short
summaries, diffs and test results. Another vendor reviews them, and the hub merges.

pitcrew is the harness in between: **one Rust binary that runs as an MCP server**. The hub
connects to it, and the workers can attach the same server, so all three share one brain.

```
You ──idea──▶ Hub CLI, your choice (PM, planner, reviewer)
              claude | codex | agy
                 │ MCP tools
                 ▼
            pitcrew (Rust MCP server)
             ├─ brain        shared by all three CLIs
             ├─ jobs         async, one git worktree per job
             ├─ router       difficulty + quota ledger + history
             └─ runners ──▶ the two CLIs that are not the hub, headless
                            codex exec … | agy -p … | claude -p … (opt-in, see 0.3)
```

The hub is chosen in `.pitcrew/config.toml` (`hub = "claude" | "codex" | "agy"`) and by which
CLI the user connects pitcrew to. `pitcrew init --hub <cli>` prints the matching `mcp add` command.

### 0.2 Why it saves money

- The expensive model (Opus) only plans and reviews. Routine cards go to cheaper models.
- The work is spread over three subscriptions, each with its own usage window, and runs in
  parallel.
- Each worker gets a small card plus brain lookups instead of the whole project, so it uses
  fewer tokens.
- Jobs return summaries, not transcripts, so the hub's context and quota last longer.

### 0.3 Hard rules (every task must keep these)

1. **Never touch logins.** pitcrew never reads, copies, stores or forwards any CLI's credentials
   or token files. It only starts the official binaries, which sign themselves in.
2. **Local and personal only.** pitcrew runs on the computer of the person who owns the
   subscriptions, for that person. No hosted mode, no shared subscriptions, no proxying
   requests for other users.
3. **The hub is driven by the user, never by pitcrew.** pitcrew only starts the worker CLIs.
   **Claude as a worker is opt-in and off by default** (`workers.claude.enabled = false`).
   Anthropic's terms restrict using the Claude subscription outside Claude Code and claude.ai.
   Running the user's own `claude -p` binary is still Claude Code, but confirm this is allowed
   (Q4) before turning it on by default. When the user enables it, `pitcrew doctor` shows a
   one-line notice about it.
4. **Documented interfaces only.** Use only the documented headless modes and config options of
   each CLI.
5. **Safe by default.** Jobs run in their own worktree. Full-access modes need an explicit
   config switch.

### 0.4 Non-goals before 1.0

A web dashboard, a learned router, hosted or team use and API-key (BYOK) runners. Section 9
lists these as later work.

### 0.5 Decisions taken (change here if needed)

- **Hub is the user's choice** (Claude Code, Codex or Antigravity). The default worker list is
  the two CLIs that aren't the hub. The hub plans, reviews and merges; it doesn't take its own
  cards in v0.x.
- **First hub supported end to end:** Claude Code (v0.1). Codex and Antigravity as hubs come in
  v0.2 (tasks 12b and 12c), since the MCP server is the same and only the hub-side skill
  differs.
- **License:** MIT OR Apache-2.0.
- **Platforms:** Windows first (the developer's machine), Linux in CI. macOS best effort.

---

## 1. Workspace layout

```
pitcrew/
  Cargo.toml                  workspace
  crates/
    pitcrew-core/               types: TaskCard, Job, Usage, Event, errors, config
    pitcrew-runners/            Runner trait + codex and agy runners + fake runner for tests
    pitcrew-store/              SQLite job store + JSONL run log
    pitcrew-git/                worktree create, diff, apply, cleanup (shells out to `git`)
    pitcrew-brain/              brain files + full-text index
    pitcrew-router/             rules, quota ledger, outcome history
    pitcrew/                    binary: `pitcrew mcp` (server), `pitcrew init|status|logs|doctor`
  plugin/                     hub side: skills and commands per hub CLI (section 6)
  tests/fixtures/<cli>/<version>/*.jsonl   recorded CLI output
  docs/
```

**Dependencies (pin in workspace):** `tokio` (full), `serde`, `serde_json`, `schemars`,
`thiserror`, `anyhow` (binary only), `clap` (derive), `tracing` and `tracing-subscriber`,
`rmcp` (official Rust MCP SDK, stdio server), `rusqlite` (bundled), `ulid`, `toml`,
`tantivy` (brain search), `portable-pty` (only if Q1 shows `agy` needs a terminal),
`assert_cmd`, `insta` and `tempfile` (tests).

---

## 2. Core definitions (normative)

### 2.1 Task card

The unit the hub hands off. Stored in the brain as `cards/<id>.json` and validated against a
JSON Schema generated by `schemars`.

```json
{
  "id": "C-0007",
  "title": "Add pagination to GET /orders",
  "goal": "Endpoint returns pages of 50 with a next cursor.",
  "context_refs": ["prd.md#orders-api", "decisions/0003-cursor-pagination.md"],
  "files_in_scope": ["src/api/orders.rs", "tests/orders.rs"],
  "acceptance": {
    "commands": ["cargo test orders"],
    "criteria": ["Existing tests still pass", "New test covers empty last page"]
  },
  "difficulty": "routine",
  "risk": "low",
  "depends_on": ["C-0004"],
  "target": null
}
```

- `difficulty` is one of `trivial`, `routine`, `hard` or `architectural`. The hub sets it when
  planning, and the router uses it.
- `target` is `null` (the router decides) or `{"cli":"codex","model":"..."}` (forced).
- A card is **done** when every `acceptance.commands` entry exits 0 in the job's worktree and a
  reviewer has approved it.

### 2.2 Job

A job is one attempt to run one card on one CLI.

State machine: `queued → running → (succeeded | failed | cancelled)`, then
`succeeded → (approved | rejected) → merged`.

Stored fields: `job_id` (ULID), `card_id`, `cli`, `model`, `worktree`, `branch`,
`cli_session_id`, `status`, `started_at`, `ended_at`, `usage`, `exit_code`, `error`, `summary`,
`attempt` (1-based).

### 2.3 Runner contract

```rust
#[async_trait]
pub trait Runner: Send + Sync {
    fn name(&self) -> &'static str;                       // "codex", "agy", "fake"
    async fn probe(&self) -> Probe;                       // installed? version? (never reads credentials)
    async fn start(&self, req: RunRequest, events: mpsc::Sender<Event>)
        -> Result<RunHandle, RunError>;                   // returns immediately
}
// RunHandle: cancel() kills the whole process tree (Windows job object / Unix process group)
//            wait() -> RunOutcome { final_text, cli_session_id, usage, exit_code }
```

`RunRequest`: `prompt`, `cwd`, `model`, `permission` (`read_only`, `edit` or `full`),
`resume: Option<String>`, `timeout`, `mcp_server` (whether to attach pitcrew's brain),
`output_schema: Option<Value>`.

Normalized `Event` types: `started`, `message`, `tool_call`, `file_change`, `usage`,
`rate_limited`, `raw` (unrecognised CLI line, kept verbatim), `completed`, `failed`.
Unrecognised lines are **never dropped**.

Error codes: `cli_missing`, `cli_version_unsupported`, `auth_required`, `rate_limited`,
`quota_exhausted`, `timeout`, `cancelled`, `cli_error`, `parse_error`.

### 2.4 CLI mapping

Flags were checked against the `--help` output of the installed versions on 2026-12-16:
**Claude Code 2.1.348, codex-cli 0.178.0, agy 1.5.32**. Neither Codex nor agy was signed in,
so output formats, event names and runtime behaviour (marked **verify**) still need the
recorded runs from task 0.

| Need | Claude Code (worker only if opted in) | Codex CLI | Antigravity CLI |
|---|---|---|---|
| Headless run | `claude -p "<prompt>"` | `codex exec "<prompt>"` (or prompt on stdin with `-`) | `agy -p "<prompt>"` |
| Event stream | `--output-format stream-json` | `--json` (JSONL; event names **verify**) | `--output-format stream-json` (event names **verify**) |
| Session id | caller-chosen with `--session-id <uuid>` | from the first event (**verify** name) | from output (**verify** name) |
| Resume | `--resume <id>` | `codex exec resume <id>` (also `fork`) | `--conversation <id>` (aliases `-r`, `--resume`) |
| Structured output | `--json-schema '<schema>'` | `--output-schema <file>` plus `-o <file>` | `--json-schema <schema or file>` |
| Model | `--model <name>` | `-m <model>` | `--model <name>`; list with `agy models` |
| Effort | `--effort <level>` | `-c model_reasoning_effort=…` (deprecated flag) or profile | `--effort none…max` |
| Working dir | process cwd, plus `--add-dir` | `-C <dir>`, plus `--add-dir` | process cwd, plus `--add-dir` |
| `read_only` | `--permission-mode plan` | `-s read-only` | `--mode plan` |
| `edit` | `--permission-mode acceptEdits` | `-s workspace-write` | `--mode accept-edits` (plus `--sandbox` for terminal limits) |
| `full` | `--permission-mode bypassPermissions` | `-s danger-full-access` | `--dangerously-skip-permissions` |
| Attach pitcrew's MCP server | `--mcp-config <json>` per run (with `--strict-mcp-config`) | per run: a profile file layered with `-p <name>`; or persistent `codex mcp add pitcrew -- pitcrew mcp --role worker` | persistent `agy mcp add pitcrew pitcrew mcp --role worker`; per run through `--settings` (**verify** key) |
| Ignore user config | `--setting-sources`, `--strict-mcp-config` | `--ignore-user-config` (auth still works) | `--settings` per session (**verify**) |
| Don't keep the session | `--no-session-persistence` | `--ephemeral` | none found |
| Timeout | enforced by pitcrew | enforced by pitcrew | `--print-timeout <s>` |
| Sign-in probe (documented command) | none; first run fails with an auth error | `codex login status` ("Not logged in") | `agy usage` fails with a sign-in message |
| Quota or usage query | none | none found (`/status` is interactive only) | **`agy usage`** (account quota usage) |
| Usage in output | final `result` line | **verify** | **verify** |
| Native agent protocol | none (ACP only through an Agent SDK adapter) | `app-server` (experimental) | **`agy acp`** (ACP stdio server) |
| Built-in worktree | none | `--worktree` (pitcrew manages its own instead) | none |
| Local models | none | `--oss --local-provider ollama|lmstudio` | none |

Notes for the runners:
- **Codex:** `-c` is marked deprecated, so prefer a generated profile file
  (`$CODEX_HOME/pitcrew-worker.config.toml`, used with `-p pitcrew-worker`) for MCP and effort
  settings. Writing that file is a config change in the user's Codex home: `pitcrew init` asks
  first. Codex can also use local models through Ollama, which could later be the cheap
  runner.
- **Antigravity:** `agy acp` means the agy runner could speak ACP (JSON-RPC, documented
  protocol) instead of parsing print-mode output. That avoids the reported bug where `agy -p`
  drops its output when stdout isn't a terminal (google-antigravity/antigravity-cli #76).
  Task 0 decides between `-p --output-format stream-json` and ACP. `agy usage` gives the quota
  ledger real numbers for Antigravity.
- **Claude Code as a worker:** don't use `--bare`, which only accepts an API key and skips the
  subscription login.
- **Event names change between versions.** Parse defensively and turn unknown lines into `raw`
  events.

### 2.5 MCP tools exposed to the hub (and optionally to the workers)

| Tool | Input | Returns | Notes |
|---|---|---|---|
| `delegate` | `card_id`, optional `cli`, optional `model` | `{job_id, cli, model, worktree}` | Returns at once. Without `cli`, the router picks one (v0.4+). |
| `job_wait` | `job_id`, `timeout_s` (max 50) | job status plus new events summary | Waits up to `timeout_s` for a change; keeps the hub from polling in a tight loop. |
| `job_result` | `job_id` | `{status, summary, diffstat, acceptance_results, usage, error}` | Summary at most ~1,500 tokens. The full transcript is never returned. |
| `job_diff` | `job_id`, optional `path` | unified diff, paged | For review. |
| `job_cancel` | `job_id` | ok | |
| `job_list` | optional filters | table | |
| `review` | `job_id`, `reviewer_cli` | `job_id` of the review job | The review job is `read_only` and returns a verdict object. |
| `job_apply` | `job_id` | merge result | Merges the job's branch into the current branch; reports conflicts and resolves nothing by itself. |
| `brain_write` | `path`, `content` | ok | v0.3: PRD, cards, decisions, conventions. |
| `brain_read` | `path` | content | v0.3 |
| `brain_search` | `query`, `k` | ranked snippets with paths | v0.3 |
| `quota_status` | none | per CLI: state, cooldown, usage this window | v0.4 |

Workers get a **restricted** tool set: `brain_read` and `brain_search` only, and `brain_write`
only under `notes/`.

### 2.6 Summary format (what `job_result` returns)

```json
{"status":"succeeded","card_id":"C-0007","cli":"codex","model":"…",
 "summary":"Added cursor pagination … (worker's final message, truncated)",
 "diffstat":{"files":3,"insertions":120,"deletions":14},
 "acceptance_results":[{"cmd":"cargo test orders","exit":0,"tail":"…last 20 lines…"}],
 "usage":{"input_tokens":…,"output_tokens":…,"duration_ms":…},
 "worktree":".pitcrew/worktrees/C-0007-1"}
```

### 2.7 Run log

Every MCP call, every runner event and every state change is added to
`.pitcrew/logs/<yyyy-mm-dd>.jsonl` as `{v, ts, job_id?, card_id?, kind, data}`. Job state also
lives in `.pitcrew/pitcrew.db` (SQLite). The log is append-only; `pitcrew logs` reads it.

### 2.8 Repo layout created by `pitcrew init`

```
.pitcrew/
  config.toml        routing rules, concurrency, permissions (committed)
  brain/             prd.md, cards/, decisions/, conventions.md, notes/ (committed)
  worktrees/         one per job (git-ignored)
  logs/              JSONL (git-ignored by default)
  pitcrew.db           (git-ignored)
```

---

## 3. Milestone v0.0: prerequisites (needs the human)

### Task 0. Install, sign in, record fixtures

**Status (2026-12-16):** both CLIs are installed (codex-cli 0.178.0, agy 1.5.32), and their
`--help` output is reflected in section 2.4. **Neither is signed in yet.** Note that on this
machine they're on the user PATH but not in shells started before the install, so `pitcrew`
must find them by searching PATH at runtime and accept an explicit path in config
(`workers.codex.path`).

**Human:** sign in to each yourself: `codex login`, and run `agy` once with no arguments.
**Agent:**
- Write `scripts/record-fixtures.ps1` (and `.sh`), which runs 4 scenarios per CLI with output
  saved under `tests/fixtures/<cli>/<version>/`: (a) read-only question, (b) edit one file,
  (c) resume that session, (d) structured output with a schema. Do this for Claude Code as well,
  for the opt-in worker.
- Fill in every **verify** cell of section 2.4 and update this plan.
- Test whether `agy -p` output survives a pipe. Also try `agy acp` and choose the agy runner's
  transport.
- Record `agy usage` output (and its format) for the quota ledger.
- Capture a rate-limit message for each CLI if one happens. If not, leave Q3 open.

**DoD:** fixtures committed (with no tokens or personal paths; scrub usernames), section 2.4
has no **verify** cells left, and the agy-pipe result is recorded.

---

## 4. Milestone v0.1: Claude hands a card to Codex

### Task 1. Workspace scaffold
Cargo workspace, crates from section 1 as empty libraries, lints
(`#![deny(missing_docs)]` on libraries), `rustfmt.toml`, MIT and Apache licence files,
`CHANGELOG.md`, `README.md` stub with the hard rules. Add a GitHub Actions matrix for
windows-latest and ubuntu-latest.
**DoD:** CI is green on both.

### Task 2. Core types (`pitcrew-core`)
`TaskCard`, `Difficulty`, `Job`, `JobStatus` (with allowed transitions), `Usage`, `Event`,
`ErrorCode`, `Config` (TOML). JSON Schema export for `TaskCard`.
**DoD:** serde round-trip tests; an illegal state transition returns an error; `insta`
snapshot of the card schema.

### Task 3. Store and run log (`pitcrew-store`)
SQLite schema with migrations (jobs, events, outcomes); a JSONL log writer (append-only, flush
per line); the `pitcrew logs` reader.
**DoD:** tests for concurrent writers from 4 tasks with no lost or interleaved lines; reopening
the database keeps job state.

### Task 4. Git worktrees (`pitcrew-git`)
`create(card_id, attempt) -> Worktree` (branch `pitcrew/<card>-<attempt>` from HEAD), `diffstat`,
`diff(path?)`, `apply(job)` (merge, reporting conflicts), `remove`. Shell out to `git`, and
fail clearly if `git` is missing or the repo is dirty in ways that matter.
**DoD:** tests on a temporary repo: create, edit, diff, apply and remove; a conflict is
reported and not resolved.

### Task 5. Runner trait and fake runner (`pitcrew-runners`)
The trait from section 2.3; process spawning with a timeout; process-tree kill (a Windows job
object, a Unix process group). A `fake` runner replays a fixture file with timings, used by
every higher-level test.
**DoD:** a cancel test shows no orphan processes on Windows and Linux.

### Task 6. Codex runner
Builds the `codex exec` command from `RunRequest` using section 2.4 and parses `--json` lines
into `Event`s. Unknown lines become `raw`. Maps exit codes and error events to `ErrorCode`.
Drops credential-like variables from the environment it passes.
**DoD:** fixture tests for all four scenarios from task 0; an unknown event type produces `raw`;
`probe()` reports the version.

### Task 7. Job manager
Queues jobs, enforces per-CLI concurrency (default 2), runs a card in a fresh worktree with the
prompt template (section 6.2), runs `acceptance.commands` after the worker finishes, builds the
summary (section 2.6), and stores everything.
**DoD:** an end-to-end test with the fake runner covers card → job → succeeded → summary with
acceptance results; a failing acceptance command gives `failed` with the output tail.

### Task 8. MCP server (`pitcrew mcp`)
`rmcp` stdio server exposing `delegate` (with `cli` required in v0.1), `job_wait`,
`job_result`, `job_diff`, `job_cancel`, `job_list` and `job_apply`. Card files are read from
`.pitcrew/brain/cards/` (a plain folder until v0.3).
**DoD:** an MCP integration test drives the server through a client harness and the fake
runner; tool schemas are snapshot-tested.

### Task 9. `pitcrew init`, `status`, `doctor`
`init` creates section 2.8's layout and `.gitignore` entries, and **prints** the
`mcp add` command for the chosen hub (`--hub claude|codex|agy`; it doesn't run it). `doctor` probes `git`, `codex` and `agy`
(installed and version) and checks the config. `status` lists jobs.
**DoD:** snapshot tests of the output; `init` is idempotent.

### Task 10. Claude Code plugin, part 1
The `plugin/` skill and `/pitcrew-plan` command (section 6.1). They teach Claude to write the PRD,
split it into cards following the schema, delegate them, wait, review the diff and apply.
**DoD:** a manual run on a sample repo (in `examples/todo-api`), with the transcript of one card
going Claude → Codex → apply saved in `docs/demo.md`.

### Task 11. Release v0.1.0
README with a quickstart, hard rules and a "what it costs your quota" note; `cargo install`
works.

---

## 5. Milestone v0.2: Antigravity, parallel work, cross-review

### Task 12. Antigravity runner
Same as task 6 for `agy`, over the transport chosen in task 0 (print mode, or ACP through
`agy acp`).
**DoD:** fixture tests for all four scenarios.

### Task 12a. Claude Code runner (opt-in)
Same as task 6 for `claude -p --output-format stream-json`, using `--session-id` so pitcrew
assigns the session id. Disabled unless `workers.claude.enabled = true`; `doctor` shows the
terms notice from section 0.3.
**DoD:** fixture tests; a test shows the runner refuses to start while disabled.

### Task 12b. Codex as hub
A Codex skill or plugin with the same instructions as section 6.1, plus `AGENTS.md` guidance.
`pitcrew init --hub codex` prints `codex mcp add pitcrew -- pitcrew mcp --role hub`.
**DoD:** a manual demo of one card going Codex → agy → apply, saved in `docs/demo-codex-hub.md`.

### Task 12c. Antigravity as hub
The same for agy (`agy mcp add pitcrew pitcrew mcp --role hub`, plus an agy plugin or skill).
**DoD:** a manual demo of one card going agy → Codex → apply.

### Task 13. Parallel scheduling and dependencies
Respect `depends_on`; run independent cards on different CLIs at the same time; global and
per-CLI concurrency limits.
**DoD:** a fake-runner test with 6 cards (some dependent) checks the order and that the limits
hold.

### Task 14. `review` tool
Starts a `read_only` job on another CLI with the card, the diff and the acceptance results, and
the output schema `{verdict: approve|request_changes, issues: [{file, line?, problem}]}`. The
default reviewer is a different vendor from the author.
**DoD:** fixture test; the verdict is stored on the job.

### Task 15. Retry with feedback
When the review requests changes or acceptance fails, `delegate` with `retry_of=job_id` resumes
the worker's session (or starts a new one) with the issues added. Default maximum 2 attempts.
**DoD:** test covering fail → retry → succeed.

---

## 6. Hub side (used by tasks 10, 12b, 12c, 19)

### 6.1 Plugin contents
- **Skill `pitcrew`:** when to delegate, how to write a good card, keeping Opus for PRD, planning
  and review, never pasting whole files into cards (use `context_refs`), and using `job_wait`
  rather than tight polling.
- **Command `/pitcrew-plan <idea>`:** interview, then PRD (`brain/prd.md`), then cards, then
  confirm with the user, then delegate.
- **Command `/pitcrew-review`:** review finished jobs, approve or request changes, apply in
  dependency order.

### 6.2 Worker prompt template (built by pitcrew, not the hub)
The card goal and criteria; the files in scope; "read context with `brain_search` and
`brain_read`; don't change files outside scope unless needed, and say so"; "run the acceptance
commands before finishing"; "end with a summary of at most 10 lines". Generated from
`brain/conventions.md` so all CLIs follow the same rules.

---

## 7. Milestone v0.3: the brain

### Task 16. Brain store
`brain_read`, `brain_write`; the path allow-list from section 2.8; atomic writes; every write
logged with who wrote it (`hub:<cli>`, `codex:<job>`, `agy:<job>`, `claude:<job>`).

### Task 17. Brain search
Index brain files and, optionally, source files with `tantivy` (BM25). Reindex on write and
when files change. Returns snippets with path and line range. No embeddings or model downloads
in v0.3, so it stays CPU-light.
**DoD:** a small labelled query set in `tests/brain_eval/` with recall@5 reported in CI (this
can later run through irbench).

### Task 18. Workers attach the brain
Runners pass pitcrew's MCP server to Codex and agy using the method recorded in task 0, with the
restricted tool set from section 2.5.
**DoD:** a fixture or live test shows a worker calling `brain_search`.

### Task 19. One source for instruction files
`pitcrew sync-instructions` generates `CLAUDE.md`, `AGENTS.md` and Antigravity's instruction file
(name confirmed in task 0) from `brain/conventions.md`, inside marked blocks that keep the
user's own text.
**DoD:** idempotent; text outside the markers is never touched.

---

## 8. Milestone v0.4: router and quota ledger

### Task 20. Quota ledger
Builds per-CLI windows (5-hour and weekly, configurable) from `usage` and `rate_limited`
events. States: `available`, `cooling_down(until)`, `unavailable(reason)`. Exposed through
`quota_status`. Subscriptions don't report what's left, so the ledger shows **observed** use
and says so.

### Task 21. Rules router
`config.toml`:
```toml
[routing.difficulty]
trivial       = [{cli="agy"},   {cli="codex"}]
routine       = [{cli="codex"}, {cli="agy"}]
hard          = [{cli="codex", model="<strongest>"}, {cli="agy", model="<strongest>"}]
architectural = "hub"      # never delegated: the hub keeps it
[routing]
reviewer = "other-vendor"
```
`delegate` without `cli` picks the first `available` entry. On `rate_limited`, mark the CLI
cooling down and requeue the job on the next entry as a new session. The worktree is kept, so
the next worker continues from the files.
**DoD:** fake-runner tests for failover, everything cooling down (wait plus message), and a
forced `target`.

### Task 22. Outcome history
For each job, record `(cli, model, difficulty, first_pass_success, attempts, tokens, duration)`.
`pitcrew stats` shows the success rate and average tokens per cell. This is the data for the
learned router later.

### Task 23. Release v0.4.0
Docs: routing guide, quota caveats, terms-of-use section.

---

## 9. Later (not scheduled)

- The hub taking some of its own cards (for example through its own subagents).
- A learned router from task 22's data.
- A local-model runner (Ollama or llama.cpp) for cheap jobs like summaries.
- BYOK API runners for team or CI use.
- A local web view of logs and jobs.
- Exposing pitcrew as an ACP agent for editors.

---

## 10. Cross-cutting requirements

- **Credentials:** a test checks that no code path opens known credential locations
  (`~/.claude`, `~/.codex`, Antigravity's config folder) except to run `--version`.
- **Windows:** paths with spaces, CRLF in diffs, process-tree kill and long paths in worktrees
  (`core.longpaths`).
- **Recorded fixtures replace live CLIs in CI.** Live tests are behind
  `PITCREW_LIVE=1` and are never run in CI.
- **Logs:** no prompt or output content at `info` level in stderr; full content only in
  `.pitcrew/logs`.
- **Docs:** every MCP tool has an example in `docs/tools.md`.

---

## 11. Open questions

- **Q1.** Exact Codex and Antigravity flags, MCP attachment and the agy pipe bug (task 0).
- **Q2.** Should we reuse an existing Rust crate that wraps several CLIs (`unified-agent-api`,
  `gate4agent`, `agent-harness`) for the runners, or keep our own? Also: should runners speak
  ACP where it exists natively (`agy acp`), so a single ACP client covers more CLIs? Decide
  before task 6.
- **Q3.** How does each CLI report rate limits (event, message text or exit code)? Needed for
  task 20.
- **Q4.** Check Anthropic's, OpenAI's and Google's current terms for scripted CLI use before
  v0.1.0. Most important: whether running the user's own `claude -p` as a worker is allowed on a
  Pro or Max plan, which decides whether task 12a can ever be on by default. Also confirm that
  headless use is acceptable for Codex and Antigravity.
- **Q5.** Do MCP tool calls in Claude Code time out below 50 seconds? If so, lower `job_wait`'s
  maximum.
- **Q6.** Should brain search index source code from v0.3, or only brain files?

---

## 12. Suggested commit sequence

`0 fixtures → 1 scaffold → 2 core → 3 store → 4 git → 5 runner+fake → 6 codex → 7 jobs → 8 mcp
→ 9 init/doctor → 10 plugin → 11 v0.1.0 → 12 agy → 12a claude worker → 12b codex hub
→ 12c agy hub → 13 parallel → 14 review → 15 retry
→ 16–19 brain → 20–22 router → 23 v0.4.0`
