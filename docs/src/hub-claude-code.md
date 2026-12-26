# Claude Code as the hub

Claude Code plans the project and reviews the work; pitcrew hands cards to the other CLIs.

## Connect it

Without the plugin, one command connects the tools:

```sh
claude mcp add pitcrew -- pitcrew mcp
```

With the plugin, you also get two commands. Start Claude Code with the plugin folder:

```sh
claude --plugin-dir /path/to/pitcrew/integrations/claude-code
```

## The commands

- `/pitcrew:plan <goal>` splits a goal into small task cards, each with commands that prove it
  is done, and saves them with `card_create`. It doesn't start any work.
- `/pitcrew:review` lists the changes waiting for you, reads each diff, and merges the ones that
  are correct. A high-risk change is never merged by the hub; it tells you to run
  `pitcrew apply <job>` yourself.

## A session

1. `pitcrew init` in your project, then connect Claude Code as above.
2. `/pitcrew:plan add a complete() function to the to-do list`
3. Ask Claude Code to delegate a card to a worker. It calls `delegate`, then `job_wait`.
4. `/pitcrew:review`

The `examples/todo-api` folder in the pitcrew repository is a small project for trying this.

> Workers can be any CLI wrapped as described in [Adding a CLI](adding-a-cli.md). Built-in
> Codex and Antigravity are built-in workers too; see [Configuration](configuration.md).
