# MCP tool reference

> **Status:** built and tested against a fake worker, and run against real Antigravity (`agy`)
> workers. Codex and Claude workers are not built.

These are the tools pitcrew gives the hub. A refused request comes back as a tool error that
says why.

| Tool | Input | Returns |
|---|---|---|
| `card_create` | a task card (see `pitcrew schema card`) | the card id |
| `delegate` | `card_id`, `cli`, optional `model`, `role` and `retry_of`. Give `cli` or `role`, not both | a `job_id`, at once; with `retry_of` (a rejected or failed job), the worker is told why that attempt was not accepted |
| `job_wait` | `job_id`, optional `timeout_s` (at most `[mcp] wait_s`, 50 by default, up to 300) | the job's status |
| `inbox_list` | none | jobs waiting for approval |
| `job_result` | `job_id` | summary, diff size, acceptance results, usage |
| `job_diff` | `job_id`, optional `path` and `page` | the unified diff, one page at a time |
| `job_cancel` | `job_id` | confirmation |
| `job_list` | optional `card_id` and `status` | matching jobs |
| `write_tests` | `card_id`, `cli`, optional `model` | a `job_id`, at once; the worker writes only the card's `frozen_tests` files, before any code exists |
| `review` | `job_id`, `cli`, optional `model` | a `review_job_id`, at once; the verdict is added to the reviewed job's `job_result` |
| `job_apply` | `job_id` | merges a successful job; conflicts change nothing |

`plan_submit` queues many saved cards for a role in one call. pitcrew starts each as soon as the
cards it `depends_on` are merged, its epic isn't paused, and the CLI that would take it has room
left in its usage window (estimated from the limits pitcrew has seen; see
[Configuration](configuration.md)). It returns at once. A card that has already failed at every
level of the ladder leaves the queue and is written to the log as `unqueued`, for you to re-plan.

`review` asks a worker from a **different vendor** than the author to read the change and answer
approve or reject, with reasons. A worker from the author's own vendor is refused, because the
same company's models tend to share blind spots. An approving review marks the job approved; a
rejecting one marks it rejected.

`job_apply` enforces what the reviews say. The hub can't merge a change that any reviewer
rejected, can't merge a high-risk change at all, and can merge a medium-risk change only after an
approving review from a vendor other than the author's. Only the founder, with
`pitcrew apply <job>`, can override a rejection; that is written to the log as
`founder_override`.

`card_create` matters for safety: pitcrew runs a card's acceptance commands on your machine,
without a sandbox. See [Vendor terms and safety](terms-and-safety.md).

## Worker tools

`pitcrew mcp --role worker` serves a smaller set, for the workers themselves. They can look things
up and leave notes, and can do nothing else: no jobs, no merging, no configuration.

| Tool | Input | Returns |
|---|---|---|
| `brain_read` | `path` (such as `prd.md` or `summaries/C-1.md`) | the file's text; paths outside the brain are refused |
| `brain_search` | `query`, optional `limit` (at most 20) | the best matches in the brain and the repository's files and symbols |
| `note_write` | `name`, `text` (at most 20000 characters) | saves `notes/<name>.md` in the brain for later workers |

`backlog_add` queues a low-risk card of kind tests, docs or refactor as background work. It is
refused unless `[backlog] enabled = true`, and the card's `backlog_goal` must name one of the
configured goals. See [Configuration](configuration.md#background-work-off-by-default).

`doc_write` lets a principal write the plan the cards link to: `prd.md`, `epics/<id>.md` or
`decisions/<NNNN>-<slug>.md` in the brain, at most 100000 characters. `charter.md` and any other
path are refused. `epic_create` writes `epics/<id>.md` from a title, a goal and a list of saved
cards, and puts each card in the epic; if any card can't be read, nothing is changed.
