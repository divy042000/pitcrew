---
name: plan
description: Split a goal into pitcrew task cards. Use when the user wants work handed to pitcrew workers.
disable-model-invocation: true
argument-hint: "[goal]"
---

Plan this goal as pitcrew task cards: $ARGUMENTS

Do not write the code yourself and do not hand anything to a worker yet.

1. Read `pitcrew.toml`. Note `[verify] allow`: acceptance commands may only start with one of
   those entries. If `.pitcrew/brain/prd.md` exists, read it.
2. Split the goal into cards that each touch about three files or fewer and can be checked on
   their own. Cards that can't be checked by a command are too vague; split them again.
3. For each card, fill in:
   - `id`: letters, digits, `-` and `_` only, such as `orders-list`.
   - `title` and `goal`: what the worker must achieve, in plain words.
   - `files_in_scope`: the files it is expected to change.
   - `acceptance.commands`: commands that pass only if the card is done, each starting with an
     allowed entry. `acceptance.criteria`: what a reviewer should check by eye.
   - `difficulty`: `trivial`, `routine`, `hard` or `architectural`; `kind`: `feature`, `fix`,
     `tests`, `docs`, `refactor` or `chore`; `epic`: a short id grouping related cards, if any.
   - `depends_on`: ids of cards that must be merged first.
   - `contracts`: any interface this card provides or relies on, so parallel cards agree.
   - `do_not_change`: files that other cards own.
4. Save each card with the `card_create` tool. If it refuses a command, change the command or
   tell the user to add it to `[verify] allow`; do not work around it.
5. Reply with a table of the cards, their dependencies, and which can start now.
