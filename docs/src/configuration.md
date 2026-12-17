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

The `[routing]` section is read but not used until automatic routing is built.
