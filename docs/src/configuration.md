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

The `[routing]` section is read but not used until automatic routing is built.
