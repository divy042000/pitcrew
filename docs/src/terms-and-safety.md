# Vendor terms and safety

pitcrew follows these rules:

1. It never reads, copies, stores or forwards any CLI's login or credentials.
2. It runs on your computer, for you. It is not a way to share a subscription.
3. It uses only documented features of each CLI.
4. Workers run in their own git worktree with limited permissions.
5. It sends no telemetry.

Each vendor's terms are your responsibility. Check the current terms for your plan, especially
before using a subscription CLI as a background worker.

## Acceptance commands run on your machine

After a worker finishes, pitcrew runs the card's acceptance commands itself, in the job's
worktree. **These commands are not sandboxed.** They run with your user account, and tests run
code the worker just wrote. Your hub writes the cards, so read the commands before you approve
them, and use pitcrew only on projects where you would run the workers' code yourself.

pitcrew removes environment variables whose names look like credentials before it runs a
worker or a command. That doesn't stop code from reading files your account can read.
