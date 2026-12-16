# Quickstart

> **Status:** setup works today. Handing a card to a real worker does not yet.

In a git repository with at least one commit:

```console
$ pitcrew init --hub claude
$ claude mcp add pitcrew -- pitcrew mcp    # init prints the command for your hub
$ pitcrew doctor                           # checks git, the config and each CLI
```

Then use `pitcrew status` to see jobs, `pitcrew logs --card C-0001` to see what happened, and
`pitcrew gc` to remove old worktrees.
