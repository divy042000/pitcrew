# Codex CLI as the hub

Codex plans the project and reviews the work; pitcrew hands cards to the other CLIs.

> **Not yet tried against a live Codex session.** pitcrew's tools are tested with a standard MCP
> client, and the command below follows Codex's documented `codex mcp add` form, but this page was
> written without a signed-in Codex to confirm every step. If something differs, please open an issue.

## Connect it

Set the hub in `pitcrew.toml` (or run `pitcrew init --hub codex`):

```toml
hub = "codex"
```

Then tell Codex about the tools:

```sh
codex mcp add pitcrew -- pitcrew mcp
```

Start Codex in your project. It sees the tools listed in [MCP tools](mcp-tools.md).

## Waiting for a worker

`job_wait` holds a call open until a job ends, pauses at a usage limit, or time runs out. It waits at
most 50 seconds by default, so a hub with a short tool timeout isn't cut off; if the job is still
running, ask again. If Codex allows longer tool calls you can raise the limit:

```toml
[mcp]
wait_s = 120   # 1 to 300
```

Keep it below the time Codex allows one tool call to take.

## A session

1. `pitcrew init --hub codex` in your project, then connect as above.
2. Ask Codex to split a goal into small task cards and save each with `card_create`.
3. Ask it to delegate a card to a worker, then `job_wait`.
4. Ask it to read each finished change with `job_diff` and merge the correct ones with `job_apply`.
   A high-risk change is never merged by the hub; run `pitcrew apply <job>` yourself.

> Workers can be any CLI wrapped as described in [Adding a CLI](adding-a-cli.md). The
> built-in workers are described in [Configuration](configuration.md).
