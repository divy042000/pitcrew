# Vendor terms and safety

pitcrew follows these rules:

1. It never reads, copies, stores or forwards any CLI's login or credentials.
2. It runs on your computer, for you. It is not a way to share a subscription.
3. It uses only documented features of each CLI.
4. Workers run in their own git worktree with limited permissions.
5. It sends no telemetry.
6. It opens no network port, except `pitcrew dashboard` while you run it: on 127.0.0.1 only, with
   a token made new at each launch. The page can merge or reject a waiting change and pause new
   jobs; those requests need the token in a header, a JSON body and a request from the page itself,
   so another website can't send them.

Each vendor's terms are your responsibility. Check the current terms for your plan, especially
before using a subscription CLI as a background worker.

## Acceptance commands run on your machine

After a worker finishes, pitcrew runs the card's acceptance commands itself, in the job's
worktree. **These commands are not sandboxed.** They run with your user account, and tests run
code the worker just wrote. Your hub writes the cards, so read the commands before you approve
them, and use pitcrew only on projects where you would run the workers' code yourself.

The `[verify] allow` list in `pitcrew.toml` limits which commands run, and no shell is used (see
[Configuration](configuration.md)). That does not contain the code under test: an allowed test
runner still executes whatever the worker wrote, and some runners have options that start other
programs. Check changes to `pitcrew.toml`, build scripts and test settings as carefully as code.

pitcrew removes environment variables whose names look like credentials before it runs a
worker or a command. That doesn't stop code from reading files your account can read.
