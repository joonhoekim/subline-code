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

## Runs

```sh
slc auto run nightly       # now, also while the automation is off
slc auto runs nightly      # past runs with their results
slc auto logs nightly      # what the last run printed
slc auto stop nightly      # end the run and its session
```

A run started by hand takes the same path as a run on the schedule. It only leaves out the check. Each run is a session named after the automation and the run, such as `nightly-7`, which you can open and type into like any other.

A program's run ends with the program: exit code 0 is a success. Its session closes, and up to 5,000 lines of its output stay in the run's log. An agent's run ends when the agent says that its turn is over. Its session stays open to be read. The next run closes it, unless you opened it after it ended. An agent that never says so runs until the limit, so use a form of the agent that ends by itself in that case, such as `-- codex exec 'Update the dependencies'`.

With `worktree = "new"` each run gets a branch `auto/NAME-DATE-TIME-RUN` and the project's own worktree settings. The setup command counts towards the limit. A setup command from `.slc.toml` that you have not approved makes the run fail, and variables that you have not approved are left out. Once the session is gone, the next run removes the worktree if it has no change, no new commit and no session. Everything else stays.

| Result | Meaning |
| --- | --- |
| `succeeded`, `failed` | What the exit code or the agent said |
| `timed-out` | Still going at its `limit`. It is asked to end, then killed after 10 seconds |
| `stopped` | Ended by you, or replaced by a newer run |
| `interrupted` | Its session or the computer went away |
| `skipped` | The run before it was still going, with `overlap = "skip"` |
| `not-needed` | The check said so |
| `missed` | Nothing could start it in time |

The check runs with `sh` in the automation's folder for up to a minute. It asks for a run by succeeding. An exit code from 1 to 125 means that no run is needed. A check that cannot run, or takes too long, is a failed run, because a silent no would stop the automation for good.

The last 50 runs that started are kept with their output, and the last 20 that did not. They are private files in `~/.local/state/subline-code/automations`. A run names the agent's conversation and the command that opens it again, where the agent told the terminal. The conversation itself is not copied.

A run that fails is sent with `subline-terminal push` where the terminal has that command. The message has the automation's name, the number of the run and its result, and never any output.
