# Troubleshooting

> **Status:** not available yet. This page is a placeholder while pitcrew is being built.

Common problems and fixes.

## pitcrew stopped while a job was running

If pitcrew is closed, killed or crashes while a worker is running, the job is not
lost. The next `pitcrew mcp` (the one your hub starts) finds jobs that have been
silent for a minute, saves whatever the worker had written on the job's branch,
and continues the job on the **same CLI**, in the same session when the CLI gave
one. Cards are never handed to a different CLI. If the CLI isn't signed in any
more, the job pauses and `pitcrew inbox` tells you.
