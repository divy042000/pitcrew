# Antigravity CLI as the hub

Antigravity (`agy`) plans the project and reviews the work; pitcrew hands cards to the other CLIs.

> **Not yet tried against a live Antigravity session.** pitcrew's tools are tested with a standard
> MCP client, and the command below follows the form described in Antigravity's documentation, but
> this page was written without a signed-in `agy` to confirm every step. If something differs,
> please open an issue.

## Connect it

Set the hub in `pitcrew.toml` (or run `pitcrew init --hub agy`):

```toml
hub = "agy"
```

Then tell Antigravity about the tools:

```sh
agy mcp add pitcrew pitcrew mcp
```

Start `agy` in your project. It sees the tools listed in [MCP tools](mcp-tools.md).

## Waiting for a worker

`job_wait` waits at most 50 seconds by default, so a hub with a short tool timeout isn't cut off;
if the job is still running, ask again. To change the limit, set `[mcp] wait_s` (1 to 300) in
`pitcrew.toml`, below the time Antigravity allows one tool call to take.

## A known problem that affects workers, not the hub

Antigravity's print mode has a reported bug when its output is piped (issue 76 in its tracker).
pitcrew pipes the output of every *worker*, so the bug matters when `agy` is a worker. A hub is
interactive and its output isn't piped, so being the hub isn't affected. Check the issue before
relying on `agy` as a worker.

## A session

1. `pitcrew init --hub agy` in your project, then connect as above.
2. Ask Antigravity to split a goal into small task cards and save each with `card_create`.
3. Ask it to delegate a card to a worker, then `job_wait`.
4. Ask it to read each finished change with `job_diff` and merge the correct ones with `job_apply`.
   A high-risk change is never merged by the hub; run `pitcrew apply <job>` yourself.

> The built-in Antigravity worker is available: turn it on with `[runners.agy]` in `pitcrew.toml`.
