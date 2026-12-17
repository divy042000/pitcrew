# Adding a CLI

Any program can be a pitcrew worker if it speaks a small line protocol. Wrap the CLI you want
in a script that does the translating, and point `pitcrew.toml` at the script.

```toml
[runners.mytool]
enabled = true
command = ["my-wrapper", "--some-flag"]
vendor = "acme"        # the company behind it; keeps cross-vendor review honest
```

pitcrew finds `my-wrapper` on your PATH (never in the project folder), starts it in the job's
worktree and talks to it over standard input and output. `pitcrew doctor` tells you whether it
was found.

## The protocol (version 1)

**Request.** pitcrew writes one JSON line to standard input and closes it:

```json
{"protocol":1,"prompt":"Create out.txt","cwd":"/path/to/worktree","model":null,"permission":"edit","resume":null,"timeout_s":3600}
```

`permission` is `read_only`, `edit` or `full`. `model` and `resume` are null unless pitcrew has
a value for them.

**Events.** The program writes one JSON event per line to standard output. The last line must
be `completed` or `failed`:

```json
{"type":"started","data":{"session_id":"abc","model":null}}
{"type":"message","data":{"text":"working on it"}}
{"type":"usage","data":{"input_tokens":1200,"output_tokens":300}}
{"type":"completed","data":{"text":"I created out.txt"}}
```

Other event types are `tool_call`, `file_change`, `rate_limited` and `raw`. A failure looks like
`{"type":"failed","data":{"code":"cli_error","message":"what went wrong"}}`. Codes:
`cli_missing`, `auth_required`, `rate_limited`, `quota_exhausted`, `timeout`, `cancelled`,
`cli_error`, `parse_error`.

A line that isn't an event is kept as a `raw` event. If the program ends without a final event,
exit code 0 is reported as `parse_error` and any other code as `cli_error` with the end of its
error output.

## What pitcrew does for you

- Runs the card's acceptance commands, rates the risk and prepares the change for review.
- Stops the program, and everything it started, on cancel or timeout.
- Removes secret-looking environment variables (names ending in `_API_KEY`, `_TOKEN` and so on)
  before starting it.

Built-in support for Codex and Antigravity is still being written; until then, a wrapper like
this is the way to use them.
