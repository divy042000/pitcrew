# Quickstart

> **Just want to see it work?** Run `pitcrew demo`. It needs only git and a signed-in Antigravity (`agy`): it makes a throwaway project, runs one card and opens the dashboard. The steps below set up a real project.

This takes a few minutes. You need a git repository with at least one commit, one
AI CLI to talk to (the hub), and Antigravity (`agy`) signed in as a worker.

```console
$ pitcrew init --hub claude          # or --hub codex, --hub agy
$ pitcrew doctor                     # checks git, the configuration and each CLI
```

`init` writes `pitcrew.toml`, allows the check commands that fit your project (`npm test`,
`cargo test` and so on), and, if Antigravity is installed but not on your PATH, writes its
location. `doctor` tells you what to fix. A CLI that isn't installed and that nothing in your
configuration uses is skipped, not failed.

Connect your hub once. `init` prints the command for your hub:

```console
$ claude mcp add pitcrew -- pitcrew mcp        # Claude Code
$ codex mcp add pitcrew -- pitcrew mcp         # Codex CLI
$ agy mcp add pitcrew pitcrew mcp              # Antigravity
```

Then ask your hub for something small and checkable, such as "add a `shout(name)` function to
`greet.js`; `npm test` must pass". The hub writes a task card, hands it to a worker in its own
git worktree, reads the result and the diff, and merges it if the change is low risk. In a
recorded run with Antigravity on Gemini Hydrogen, a card like this took about half a minute from
card to merged commit. Changes rated high risk wait for you.

## What you do day to day

| You want to | Run |
|---|---|
| See what is waiting for you | `pitcrew inbox`, or `pitcrew dashboard` for a page with diffs and buttons |
| Merge a change yourself | `pitcrew apply <job>` |
| Take a merged change back out | `pitcrew undo <job>` |
| See how each worker is doing | `pitcrew stats` |
| See what happened | `pitcrew logs --card C-0001`, or `pitcrew digest` |
| Clean up old worktrees | `pitcrew gc` |

If pitcrew or your computer stops while a worker is running, the job continues the next time
the hub starts pitcrew. See [Troubleshooting](troubleshooting.md).
