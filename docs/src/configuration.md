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

[logs]
redact = false            # true: keep lengths, not prompt or output text
```

The `[routing]` section is read but not used until automatic routing is built.
