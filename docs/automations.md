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
max_parallel = 4            # the most runs at once with "parallel"
limit = "2h"
late = "1h"
check = "git fetch -q && ! git diff --quiet HEAD origin/main"
```

## Times

Cron times follow the time zone in the file, or the one of the computer. Everything is shown on the clock of the computer.

When the clocks change, a chosen hour runs once. A time that is skipped runs as soon as the change is over, and a time that comes twice runs at its first pass. A schedule for every hour goes by elapsed time instead, so `30 * * * *` neither stops for an hour nor doubles up. An `every` schedule counts from the moment it was set.

A new schedule, and one that is turned on again, starts from that moment. Times before it are never made up. A single `at` time comes once, also when the computer moves to another time zone, and a time that ran does not run again when the clock is set back.

## Runs

```sh
slc auto run nightly       # now, also while the automation is off
slc auto runs nightly      # past runs with their results
slc auto logs nightly      # what the last run printed
slc auto stop nightly      # end the run and its session
```

A run started by hand takes the same path as a run on the schedule. It only leaves out the check. Each run is a session named after the automation and the run, such as `nightly-7`, which you can open and type into like any other.

A program's run ends with the program: exit code 0 is a success. Its session closes, and up to 5,000 lines of its output stay in the run's log. An agent's run ends when the agent says that its turn is over. Its session stays open to be read. The next run closes it, unless you opened it after it ended. An agent that never says so runs until the limit, so use a form of the agent that ends by itself in that case, such as `-- codex exec 'Update the dependencies'`.

The agent of a run cannot choose that a worker it starts never asks for permission. Only your own default can. [Orchestration](orchestration.md) has the rule. A script of yours after `--` counts as you.

With `worktree = "new"` each run gets a branch `auto/NAME-DATE-TIME-RUN` and the project's own worktree settings. The setup command counts towards the limit. The check and the creation of the worktree come before it and have 10 minutes together. Then they are ended, with the hooks that Git started, and the run is `failed`. `slc auto stop` and the page also end a run that is still there. A setup command from `.slc.toml` that you have not approved makes the run fail, and variables that you have not approved are left out. Once the session is gone, the next run removes the worktree if it has no change, no new commit and no session. Everything else stays.

| Result | Meaning |
| --- | --- |
| `succeeded`, `failed` | What the exit code or the agent said |
| `timed-out` | Still going at its `limit`. It is asked to end, then killed after 10 seconds |
| `stopped` | Ended by you, or replaced by a newer run |
| `interrupted` | Its session, the computer or what was starting it went away |
| `skipped` | The run before it was still going, with `overlap = "skip"`, or as many as `max_parallel` allows were, with `"parallel"` |
| `not-needed` | The check said so |
| `missed` | Nothing could start it in time |

The check runs with `sh` in the automation's folder for up to a minute. It asks for a run by succeeding. An exit code from 1 to 125 means that no run is needed. A check that cannot run, or takes too long, is a failed run, because a silent no would stop the automation for good.

The last 50 runs that started are kept with their output, and the last 20 that did not. They are private files in `~/.local/state/subline-code/automations`. If a list of runs is damaged, the page and the commands name its file, and the automation does not run until you repair or remove it. A run names the agent's conversation and the command that opens it again, where the agent told the terminal. The conversation itself is not copied.

The first failure of a series is sent as [`slc notify`](orchestration.md#messages-to-the-user) sends one, and so is the first success after it. The failures in between are only recorded. A message that could not be sent is tried again at the next failure. An agent that waits for your answer is told by the terminal itself each time, as in any session. The message has the automation's name, the number of the run and its result, and never any output.

## Starting on time

slc has no program that is always running. Turn the schedule on once:

```sh
slc auto service install
```

It shows the files it is about to write, asks, and turns on a timer that calls `slc auto tick` every minute: a user unit of systemd in `~/.config/systemd/user` on Linux, a launchd agent in `~/Library/LaunchAgents` on macOS. `--dry-run` only shows the files. `slc auto service status` says whether anything starts automations, and `slc auto service uninstall` removes the files and the timer. Times from before the timer was turned on are not made up.

Where neither exists, `slc auto serve` does the same from a terminal until you end it. Both can run at once: a run is recorded with its time under a lock before it starts, so no time starts two runs. A scheduler that is cut off in between leaves a run that is `interrupted`.

The files hold the path of slc and a few variables of the shell that installed them, among them `PATH`, `SHELL`, the language and the `XDG` folders. Install again after you change these. Other variables of your shell, such as a key for a service, are not there. Give them to a project in its settings, or read them in the program itself.

On Linux the timer runs while you are logged in. `loginctl enable-linger` keeps it, and what it starts, without a login.

### Updates and Nix

The timer calls slc by a path that stays the same, such as `~/.local/bin/slc` or a link in a profile. The next minute after an update already uses the new version, and a run that is going keeps the one it began with. If an update of the terminal changes its protocol meanwhile, slc can no longer see that the agent of such a run is done, so the run goes on to its limit and is `timed-out`. A path in `/nix/store` is never written, because a garbage collection could remove it after an update. If slc is only known by such a path, the installation refuses and says so. Folders of the store are left out of `PATH` too.

### A computer that was asleep

The timer comes back as soon as the computer wakes. A run that is less late than `late` allows, an hour unless you say otherwise, then starts. If several times passed, only the last one counts. A run that is later than that is recorded as `missed`.

If the terminal's daemon is not running, a run starts it as slt does. Under systemd it gets a scope of its own, so that it and your sessions do not depend on the timer.

## In the workbench

Press `J`, or right-click a project and choose **Automations…**. The page shows each automation with its schedule, its next run and its last result, and says what went wrong where a run failed.

| Key | On the list | On the runs of one automation |
| --- | --- | --- |
| `Enter` | Shows its runs | Shows what the run printed |
| `Space` | Turns it on or off | |
| `n` | Starts a run now | Starts a run now |
| `o` | Opens the last session of its runs | Opens the session of the run |
| `s` | Ends that session or a run that is still starting, after a question | Ends the run, after a question |
| `e` | Opens its file in your editor | |
| `Esc` | Closes the page | Goes back to the list |

A session opens in the worktree of its run, so the project has to be in the project list.
