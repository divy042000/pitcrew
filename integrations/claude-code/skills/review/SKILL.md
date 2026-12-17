---
name: review
description: Review finished pitcrew jobs and merge the good ones. Use after workers have finished.
disable-model-invocation: true
---

Review the pitcrew jobs that are waiting for a decision.

1. Call `inbox_list`. If it is empty, say so and stop.
2. For each job, call `job_result` and `job_diff`. Read the whole diff, not only the summary.
3. Check it against the card: does it do what the goal says, keep the contracts, and leave
   `do_not_change` files alone? Check that the acceptance commands passed and that the tests
   test the right thing, not just something that passes.
4. If it is correct, call `job_apply`. If it is not, say what is wrong and what to try next;
   do not merge it.
5. If `job_apply` refuses a high-risk change, tell the user to run `pitcrew apply <job>`
   themselves. Never run that command yourself.
6. Finish with one line per job: merged, sent back, or waiting for the user.
