# Automations

An automation starts an agent or a program at set times. It is a file of yours, and nothing else starts one: a repository or a page cannot add, change or enable an automation.

```sh
slc auto add nightly --cron '0 2 * * mon-fri' --new-worktree \
  --agent claude --prompt 'Update the dependencies and run the tests.'
slc auto add backup --every 6h --folder ~/notes -- ./backup.sh
slc auto list
```

`slc auto --help` lists every option. `slc auto edit NAME` changes the options you name and keeps the rest. Without options it opens the file in your editor.

## The file

Each automation is a private file `~/.config/slc/automations/NAME.toml`. The keys are named like the options. An edit by command keeps your comments. An unknown key is an error, because a misspelt one would silently change what a run does.

```toml
folder = "/home/me/project"
worktree = "new"            # a worktree of its own for each run
agent = "claude"            # or command = ["make", "test"]
prompt = "Update the dependencies and run the tests."
cron = "0 2 * * mon-fri"    # or every = "6h", or at = "2030-01-31 09:00"
timezone = "Europe/Berlin"  # the computer's own when left out
enabled = true
overlap = "skip"            # or "parallel" or "replace"
limit = "2h"
late = "1h"
check = "git fetch -q && ! git diff --quiet HEAD origin/main"
```

## Times

Cron times follow the time zone in the file, or the one of the computer. Everything is shown on the clock of the computer.

When the clocks change, a chosen hour runs once. A time that is skipped runs as soon as the change is over, and a time that comes twice runs at its first pass. A schedule for every hour goes by elapsed time instead, so `30 * * * *` neither stops for an hour nor doubles up. An `every` schedule counts from the moment it was set.

A new schedule, and one that is turned on again, starts from that moment. Times before it are never made up.
