# Troubleshooting

Common problems and fixes.

## pitcrew stopped while a job was running

If pitcrew is closed, killed or crashes while a worker is running, the job is not
lost. The next `pitcrew mcp` (the one your hub starts) finds jobs that have been
silent for a minute, saves whatever the worker had written on the job's branch,
and continues the job on the **same CLI**, in the same session when the CLI gave
one. Cards are never handed to a different CLI. If the CLI isn't signed in any
more, the job pauses and `pitcrew inbox` tells you.

## `pitcrew doctor` says a CLI is not found

Set the CLI's location in `pitcrew.toml`, for example `[runners.agy]` with `path = "C:/Users/you/AppData/Local/agy/bin/agy.exe"`. `pitcrew init` writes this for Antigravity when it is installed in its default Windows folder but not on your PATH. A CLI that is missing and that nothing in your configuration uses is shown as `skip`, not as a problem.

## A worker finished and changed nothing

The job fails with "the worker changed no files, so there is nothing to merge", and keeps whatever the worker said. Read it with `pitcrew logs --card <id>`. A common cause is a card that asks for something the card itself forbids, for example a change to a file listed in `do_not_change`.

## A job fails and says the worker "was not allowed to do" something

Headless Antigravity cannot ask for permission. pitcrew allows only the card's own check commands, so any other command ends the worker's turn with no result. Workers are told this and can still read and search files. If a card needs another command, add it to the card's acceptance commands.

## `pitcrew apply` or the hub's `job_apply` refuses a change

A change rated high risk (it touches dependencies, build or CI files, or a protected path) is merged only by you, with `pitcrew apply <job>`. `pitcrew inbox` lists what is waiting.

## The charter is "not approved"

Autonomy stays at the lowest level until you run `pitcrew charter approve`. Editing `pitcrew.toml` or `.pitcrew/brain/charter.md` cancels the approval, so approve again after reading the change.

## A worker seems stuck

Antigravity shows nothing until a run ends, so a stuck run can't be seen while it happens. Each run is stopped after `timeout_minutes` (30 by default) and the job fails. Change it per CLI, for example `[runners.agy]` with `timeout_minutes = 15`.

## The dashboard is not open

`pitcrew dashboard` is a separate program that you start; nothing starts it while a hub is working. It opens your browser and prints the address, which includes a one-time token. Keep it running, and use `--no-open` to only print the address. It shows the same jobs as `pitcrew status`.
