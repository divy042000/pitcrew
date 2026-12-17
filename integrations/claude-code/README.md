# pitcrew plugin for Claude Code

Makes Claude Code the hub: it plans and reviews, and pitcrew hands the work to other CLIs.

What it adds:

- The pitcrew MCP tools (`card_create`, `delegate`, `job_wait`, `job_result`, `job_diff`,
  `job_apply` and the rest), by running `pitcrew mcp`.
- `/pitcrew:plan <goal>` splits a goal into task cards.
- `/pitcrew:review` reviews finished jobs and merges the good ones.

You need the `pitcrew` program on your PATH and a project set up with `pitcrew init`.

Try it without installing:

```sh
claude --plugin-dir /path/to/pitcrew/integrations/claude-code
```

Check the plugin files with `claude plugin validate /path/to/pitcrew/integrations/claude-code`.
The same connection without the plugin is one command: `claude mcp add pitcrew -- pitcrew mcp`.
