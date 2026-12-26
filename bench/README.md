# Benchmark tasks

Ten small JavaScript tasks. Each has a starting project in `repo/`, a visible example test, and
`hidden/` tests that decide whether it passed. Needs Node 20 or later.

```console
$ pitcrew bench run                          # every worker, both arms, once
$ pitcrew bench run --cli agy --runs 5       # one worker, five times
$ pitcrew bench run --task duration --arm solo
```

`solo` gives the worker the task alone; `pitcrew` adds the context bundle. Every run uses your
allowance. Results are kept in `.pitcrew/results/`.

These tasks are tiny. They check that the harness and runners work, and they will not show much
difference between the arms. Add larger tasks from your own projects before you draw conclusions.
