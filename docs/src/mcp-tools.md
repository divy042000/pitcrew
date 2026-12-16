# MCP tool reference

> **Status:** built and tested against a fake worker. No real worker CLI is supported yet.

These are the tools pitcrew gives the hub. A refused request comes back as a tool error that
says why.

| Tool | Input | Returns |
|---|---|---|
| `card_create` | a task card (see `pitcrew schema card`) | the card id |
| `delegate` | `card_id`, `cli`, optional `model` | a `job_id`, at once |
| `job_wait` | `job_id`, optional `timeout_s` (at most 50) | the job's status |
| `inbox_list` | none | jobs waiting for approval |
| `job_result` | `job_id` | summary, diff size, acceptance results, usage |
| `job_diff` | `job_id`, optional `path` and `page` | the unified diff, one page at a time |
| `job_cancel` | `job_id` | confirmation |
| `job_list` | optional `card_id` and `status` | matching jobs |
| `job_apply` | `job_id` | merges a successful job; conflicts change nothing |

`card_create` matters for safety: pitcrew runs a card's acceptance commands on your machine,
without a sandbox. See [Vendor terms and safety](terms-and-safety.md).
