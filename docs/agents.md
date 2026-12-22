# Sessions and agents

Click **+** in the tab bar or press `n` to [open a shell or an agent](#starting-an-agent). The terminal daemon chooses an unused name for a shell, such as `hopper`, falling back to a number. Older random `shell-` names appear as `Shell 12`, for example.

Open **Agents** to switch sessions. A session can label its tab with a status report such as `subline-terminal status busy 'Check tab focus'`. A recognised agent’s terminal title can also supply the label. The pane header keeps the session name alongside the title.

An arrow beside a state points to a nested session. Click the state to open that session in its own checkout.

While a session is working, a moving mark appears in Workspace, Overview, Agents and its terminal tab. Waiting, monitoring, completed and failed sessions keep still.

A leading `~` marks a state inferred from a notification, recent output from a recognised agent, or a detached child command. Only an explicit report shows `done` or `error`. Three seconds of silence can clear an inferred working state. It cannot complete a turn.

## Starting an agent

Click **+** beside the tabs, **New session** in Overview or **New** in the status bar, or press `n`. Choose a shell or a coding agent found on `PATH`, optionally type a first prompt, and click **Start** or press Enter. Alt+Enter adds a line to the prompt. The session opens as a tab of the current pane. The dialog selects the last choice made in the project. Press `T` or choose **New shell** in a context menu to open a shell directly. To end a session, right-click it or its tab and choose **End session…**. Closing its tab leaves it running.

The workbench knows Claude Code, Codex, Gemini CLI, OpenCode, Copilot CLI, Cursor Agent, Amp, Aider, Goose, Qwen Code, Crush and Droid. The first prompt is an argument of the program, so nothing is typed into the session. Copilot CLI, Amp, Aider, Goose and Crush take their first prompt after they start. If a program ends within ten seconds, the status line shows its command so that you can run it in a shell and read the error.

To add an agent, change a known one or hide it, create `~/.config/slc/agents.json` (or the same file under `$XDG_CONFIG_HOME`):

```json
{
  "agents": [
    { "id": "claude", "command": ["claude", "--permission-mode", "plan"] },
    { "id": "aider", "hidden": true },
    {
      "id": "review",
      "name": "Codex review",
      "command": ["codex", "--profile", "review"],
      "prompt": "argument",
      "resume": ["codex", "resume", "{id}"]
    }
  ]
}
```

An entry with the `id` of a known agent changes only the fields it names. `prompt` is `"argument"`, `{"option": "--name"}` or `"none"`. `resume` is the command that continues a conversation, with `{id}` in place of its ID. A mistake in the file appears in the dialog and leaves the known agents available.

### Model, effort and permissions

In the dialog, press Tab or click **Options** to choose how the agent starts: its model, effort and permissions, further arguments and variables. slc asks Codex, OpenCode and Cursor Agent for their models when you open the page. For the others, type a name as the agent knows it. The list of agents shows the command that each will run.

**Keep for** decides what happens next. *This time only* changes one start. *This project* and *Every project* make it a default, which also applies to an agent started with a worktree, by an automation or from the command line. A conversation that is resumed keeps its own model and effort and gets the rest.

| Permissions | Meaning |
| --- | --- |
| `plan` | Plans, changes nothing |
| `ask` | Asks first |
| `edits` | Edits files, asks for the rest |
| `auto` | Decides itself what to ask |
| `skip` | **Never asks permission.** Shown in red wherever it applies |

An agent offers only the modes its own command line has. The warning also appears when an argument you wrote does the same, such as `--dangerously-skip-permissions`, as far as slc knows the arguments of that agent.

An agent does not start while the file with your defaults has a mistake that makes it unreadable, because a mode such as `plan` would be lost. The message names the line.

The same from a shell:

```sh
slc agent set claude model opus                    # a default for every project
slc agent set claude permissions plan --project    # for this project
slc agent set codex env.RUST_LOG debug
slc agent unset claude model
slc agent defaults claude                          # what applies here, and which file says so
slc agent defaults claude --show-values            # with the values of variables
slc agent models codex
slc agent start claude --model sonnet --effort high ~/project
```

The defaults are the tables `[agents.NAME]` in `~/.config/slc/defaults.toml` and in the [project's settings](projects.md). A repository's `.slc.toml` can suggest a model and an effort. It cannot set arguments, variables or permissions.

### From the command line

`slc agent list` prints the installed agents. `slc agent start claude --prompt "Fix the failing test" ~/project` starts one from the command line and prints its session number.

## Agents

Click **Agents** or press `2` to open a session or revisit a conversation in the current worktree.

When a lead delegates work, keep talking to the lead in the same conversation. The lead checks the results, explains what changed and asks for your input when a decision requires it. Workers can [delegate independent work](orchestration.md#delegating-from-a-worker) within a shared budget of 20 worker assignments per root run, including the first. Adjust it with `slc task start T1 --max-workers N -- PROGRAM`. A lead sees all its workers with `slc task workers` and can have its session [woken when one needs it](orchestration.md#waking-the-lead). Linked workers appear by name in the expanded Workspace tree. These rows are read-only. The lead handles their messages.

An agent can send you a message with `slc notify 'TEXT'` when nobody is at the window. It goes out through the command set as `push.command` in the settings of subline-terminal. A worker's message [goes to its lead](orchestration.md#messages-to-the-user) unless the lead lets it through.

[A Telegram bot of your own](telegram.md) brings questions to your phone and takes your answers. From there you can also see your sessions, send an agent a line or a picture, follow and stop its work, and start an agent in a project you allowed. `slc telegram send FILE` sends files to the phone. Permission requests can be answered there too once you turn that on. Set it up with `slc telegram setup`.

To give your agents the [subline-code skill](../skills/subline-code/SKILL.md), run `slc skill install`. It writes the skill for the agents it finds, or into a folder you name. After an update of slc, `slc skill check` shows which copies are from another version and what differs. `slc skill update` replaces them, except behind a link. A file that you edited is kept beside the new one, as `SKILL.md.before-subline-code`, then `-2` and so on, and the command names it. It covers assignments, questions, review and handoffs. Opening the workbench alone does not start a lead.

Any session can open, read and operate a web page with [`slc browser`](browser.md). The sessions of a worktree share one browser without a window. Run `slc browser show` to look at its page and `slc browser list` to see what runs. Workers use [a browser of their own](orchestration.md#browser-previews) over HTTP or HTTPS within their assignment. Each managed browser uses a fresh profile. Set `SUBLINE_CODE_BROWSER_LOCAL_ONLY=1` to restrict browser commands and preview actions to local pages.

**Agents** shows [listening TCP ports](ports.md) for each local session and its child processes. Run `slc ports` for the full list or `slc ports --json '#42'` for one session. Verify the service and protocol before opening a URL.

The list includes live sessions and the conversation records reported by subline-terminal. The newest conversation for a session in this worktree appears with its live session. Older reports show metadata, including the folder and a transcript path when provided.

Open a past conversation and click **Resume** or press `O` to continue it with the agent's own command in its folder. It opens as a new tab. The context menu of the list has the same command. Both say **NEVER ASKS PERMISSION** when your defaults, or the agent's command for this, let it continue without asking. If the conversation is running in a session, slc goes there, also when another window has just resumed it. slc cannot see an agent in a terminal outside subline-terminal or on another machine, so end it there first. slc never runs a reported command line: it reads which agent and which conversation it names, and uses the command of that agent in `slc agent list`. If the folder is gone or the agent is not installed, slc says so.

## Questions for you

An agent can put a decision to you with [`slc ask`](orchestration.md#questions-to-the-user). The status bar then shows **1 for you**, the worktree gets a count such as **?1**, and its overview lists the question. Nothing opens by itself. Click one of them or press `W` to see the card.

Choose an option by click or number and then **Send**. **Write** takes an answer in your own words, and **Decline** a reason why not. **Next** goes to another question. A question longer than the card has to be scrolled to its end before anything is sent. The answer goes back to the session that asked.

Permission requests of agents in sessions you opened show on the same kind of card, with the tool, the folder it runs in and the whole command or edit. Choose **Allow this once** or one of the agent's own lasting choices, or press `x` to deny with a reason. Enter alone allows nothing: an option has to be chosen first. This needs `hold_permissions = true` under `[agents]` in the settings of subline-terminal and its hook in the agent. Otherwise the agent asks in its own terminal as usual. A worker's request goes to its lead.

### Context and usage limits

The line above an open session of Claude Code or Codex shows how full its context is. The figure comes from the record that the agent writes, so it needs the agent's hook, and nothing is estimated. Codex also records how much fits. Claude Code tells that only to its status line, so without `slc usage claude` there (see [CLI usage](#cli-usage)) the line shows tokens and no percentage.

When the last turn ended at a usage limit, the same line shows when the limit resets, with a button to continue then. This is off unless you turn it on, and it counts for that one session. You can also turn it on before a limit is reached, with **Continue after a usage limit** in the menu of the tab, or `slc continue on SESSION`, which also works for the session of a worker. `slc continue` lists the sessions it is on for.

A helper in the background then waits for the reset and types this once: `The usage limit has reset. Continue where you stopped.` It does so only while the limit is still the last thing in the record, the agent is in front, and no question or unsent text of yours is there. It waits one minute after the reset, and five for Claude Code, which can continue by itself. When the line could not go in within 30 minutes after the reset, it gives up. The line above the session says so either way, and a click there turns it off.

## CLI usage

The status bar shows the higher percentage used for each CLI, marked **CX** for Codex and **CL** for Claude. The period is five hours (`5h`) or seven days (`7d`). In narrow windows the summary shrinks to fit, down to a single **Usage** button.

Click or tap the summary to see both periods, their reset dates and times in your local time zone and, when space permits, the time remaining. Close the details with **×**, a click outside or Esc. With workbench focus, press `U` to toggle details. **Settings → Usage limits** hides the summary. Run `SLC_USAGE=0 slc` to disable usage reads and the display.

The workbench checks local reports every 30 seconds. A percentage can lag behind the service until the CLI reports again. Each figure disappears after its reset time. Values are shared across projects and reflect the last local report, including after a change of account. The workbench never signs in or makes a usage request.

- Codex usage comes from rate limit events near the end of recent session files under `$CODEX_HOME/sessions` (default `~/.codex/sessions`).
- Claude Code can share its [status line input](https://code.claude.com/docs/en/statusline) with `slc usage claude`. This optional command reads JSON from stdin, stores only percentages, reset times and how many tokens fit in the context of each conversation in the workbench state directory and prints nothing. In an existing Bash status line script, add the following before the script reads stdin. Keep the rest of the script in place.

  ```bash
  exec < <(tee >(slc usage claude))
  ```

### After a reboot

A reboot ends every session. While slc runs, it notes which sessions are open in its worktrees: their names, folders, agents with their conversations, and the places of their tabs. When their daemon is gone, the Overview shows for example **3 sessions from before**. Click it or press `B` to choose which ones to open again. Each row says what it will run:

- An agent whose conversation is known continues it.
- Another agent starts with a new conversation.
- Everything else opens a shell in the same folder. slc does not repeat commands.

Nothing starts until you press Enter or click **Open**. Space or a click selects a row. A row whose folder or agent is gone, or whose conversation is open already, says so and cannot be selected. In a worktree without open tabs the sessions return to their tabs and splits. **Forget** removes the list after a question.

Sessions that you closed are not offered. slc has to be running to see that, so a session closed while no slc was open can still be listed. The page shows about when each one was last seen. Sessions on another machine and folders whose names are not UTF-8 are not noted.

**Keep last screens** in Settings also saves the last 200 rows of each session, so that **Screen** can show them. It is off by default because a screen can hold secrets. The rows stay in a private file on this computer. They are deleted when you open or forget the session, or when you turn the setting off.

### Reading a conversation

For Claude Code, Codex, Gemini CLI and OpenCode, a past conversation opens as its turns: your messages, the answers, tool calls with their results, thinking, edits as diffs, errors, and after each turn the model and its tokens where the record has them. To read the conversation of a live session, open its tab and press `m`, or choose **Read conversation** in the context menu of the list. Other agents show only metadata.

- Answers look like Markdown files do. The web addresses of their links follow below the text.
- Tool calls and thinking are folded. Click one to unfold it, or press `z` for all of them.
- `{` and `}` go to your previous and next message.
- **Copy** beside a message, a block of code or an unfolded result copies just that, as it was written. `y` or **Copy** above the page copies your message and the answers of the turn on screen. Right-click a row for the same and for the input or the patch of a tool call. Very long results are cut at 64 KB.
- Under each turn that edited files, a row such as **3 files changed +12 −4** names them. Click it for the list. **Diff**, or a click on a file, opens the edits of the turn as a [diff](changes.md) with all of its controls. It shows what the agent wrote then, with several edits of one file below one another, and not what became of the file since. Changes made by commands are not in it.
- **Find** or `Ctrl+F` searches the whole record. Enter or **↑** looks upwards, and the down arrow or **↓** looks downwards. Esc stops a search and closes the line.
- At the end the view follows new messages. After scrolling up it stays where it is, and **↓ Latest** goes to the end.

slc reads the file of Claude Code or Codex from its end and loads earlier parts as you scroll, so large records open quickly. Gemini CLI and OpenCode change what they wrote before, so their conversations are read whole, up to 64 MB, and OpenCode's from its database without writing to it. slc keeps no copy and sends nothing. Records of a kind it does not know are skipped and counted in the last row.

### Searching past conversations

Click **Search** in **Agents**, or press F12 and type `past`, to look through all conversations that Claude Code, Codex, Gemini CLI and OpenCode had on this machine. Without words the page lists the latest conversations.

- A match has all of the words, in any order. A word also finds longer ones that start with it, and Korean, Chinese and Japanese are found by any part of a word. Put a phrase in double quotes.
- The buttons narrow the list to this project, one agent or a time. Alt+P, Alt+A and Alt+T do the same.
- Press ↓ to go to the list and Enter to open the conversation at the match. Ctrl+F goes on from there.

Your messages and the agents' answers are searched, not the output of tools and not what agents said to their helpers. The first search builds an index in the state directory. The newest conversations are there within a second, and the page says how far it is. The index keeps the words of up to 512 MB of text and leaves out the oldest conversations beyond that. It grows only while a page or a command uses it, and a page that is open again after a start waits for a click or a key. **Search conversations** in Settings turns searching off and deletes the index, and `slc conversations clear` deletes it until the next search. See [what the workbench may read](boundaries.md).

`slc conversations search` does the same for scripts and agents. It covers the project it runs in unless you add `--all-projects` or name another one, and `slc conversations read` prints the messages at a match:

```sh
slc conversations search --since 30d 'file lock'
slc conversations search --all-projects --agent codex 'file lock'
slc conversations read ~/.claude/projects/…/ID.jsonl --at 48213
```

### Handing work to another agent

**Hand off** above a conversation, or in the context menu of a session in **Agents**, starts another agent with a brief. slc drafts it from the record: the first request as the goal, the last request and answer as the state, the files that were edited, room for open points and where the record is. Choose the agent with Tab or a click, edit the brief, and press Ctrl+S to start the agent in this worktree. The first agent goes on undisturbed.

The new agent gets the brief as its first prompt, in the arguments of its command, and can read more with `slc conversations read`. The conversation itself is not converted. Agents that take no prompt at the start are not offered.

### Handing over what is on screen

Some pages have a button that turns what they show into a brief for an agent. It is there only while there is something to hand over and an agent to take it. Every button is also a command in the [jump list](window.md).

| Page | Button | What the brief has |
| --- | --- | --- |
| Commit tab, after a hook or Git refused the commit | **Hand to an agent…** | The reason and the end of the output |
| Branch tab, after a push, pull or another command failed | **Hand to an agent…** | The command, the reason and the end of the output |
| Branch tab, while files are in conflict | **Hand to an agent…** | The stopped operation, the names of both sides and the files |
| Pull request with failed checks, or the log of one | **Hand to an agent…** | The failed jobs and steps, and the lines around the failure of up to three logs |
| Pull request with open review comments | **Hand comments to an agent…** | The comments you choose from a list, with file and line |
| Issue | **Hand to an agent…** | Its address and the command that prints it. The form for a new worktree follows and starts the agent there |

The dialog is the one described above. It also lists the agents that run in this worktree already, marked with `▸`: choose one to send it the brief instead of starting another. It is typed there as one paste with Enter. Checks and comments need a worktree that has the pull request.

Output, logs and comments come from programs and other people. They are quoted line by line and the brief says that they are data. Read them before you send them. A space after `@` keeps an agent from reading a name in them as a file to attach.

An agent started this way is told to ask permission, even if you or its own settings let it start without questions elsewhere. Some agents have no option for that. The dialog then says that their own settings decide. A running agent that was started with the questions turned off is refused, also behind a wrapper script. slc sees only how that agent was started, not a mode you changed inside it or in its settings.

### Drafts of short texts

**Draft** on the commit tab writes a commit message from the staged changes. **Draft** (Alt+D) in the dialog for a new pull request writes its title and description from the commits and the changes against the base branch as it was last fetched. **Draft it…** on the page of a branch without a pull request opens that dialog with a draft on its way.

The first press says which agent gets your code, and the second agrees to that for this project and its worktrees. If another program answers to that name later, slc asks again. The agent runs without a window, has three minutes and can only read. It starts in an empty folder, so instructions, hooks and servers of the repository do not reach it.

Files that Git ignores, files with names such as `.env` or `id_ed25519` and changes with something like a key in them are left out. **A secret under an ordinary name goes along**, because this is no scanner. The note below the draft names the first five files that were left out, and counts binary files and those too long to be given in full. Press the button again to cancel. The draft goes into the field for you to edit, and **Undo draft** brings your text back. If you typed meanwhile, your text stays until you press **Use draft**. A draft is dropped if the branch, the staged changes or the base branch changed before it arrived. Nothing is committed or published by itself.

Drafts work with Claude Code and Codex, which can be told on the command line to only read.

### Instructions for agents

**Instructions for agents…** in the jump list has the text and the agent for each of these buttons and drafts, for this project or for every project. slc puts the facts below your text. A repository can suggest texts, see [project settings](projects.md#instructions-for-agents).

### Tokens and cost

**Tokens** on that page, or `slc conversations tokens`, adds up what the records say about each request, by day, project, agent or model. Use ← and → or the buttons to change the grouping. Requests of helpers count. A request that a resumed or split conversation repeats counts once. The command counts the project it runs in, unless you add `--all-projects` or `--project FOLDER`.

The cost follows the list prices of the providers, with cheaper cached input and the higher rates for long requests. It is what the requests would cost through the API, not what a subscription costs. Discounts, priority tiers and tools with a price of their own are not in it. A model without a price in the table adds nothing, and the page names it. A **+** beside a cost says that some requests have no price.

The table has a date. To change it, write entries in the form of `slc conversations prices` to `prices.json` in the workbench's configuration folder. They replace the built-in ones for the same model, and the page names both dates:

```json
{
  "dated": "2027-01-15",
  "models": {
    "some-model": [
      { "rate": { "input": 2, "cached": 0.2, "write": 2.5, "write_long": 4, "output": 10 } }
    ]
  }
}
```

Prices are in dollars for a million tokens. `from` gives an entry its first day, and `long` a second rate for requests that read more than a number of tokens.

An open terminal tab stays in its worktree in this window, including after `cd` into another checkout or outside the workspace. Closing the tab releases that association. Sessions without a tab belong to the most specific worktree matching their reported directory or working directory. Unmatched children inherit their parent's worktree. Past conversations use their own reported directory when available. The hosting session is hidden.

Choose a live session, click its tab or click its pane to type immediately. The click that takes focus stays in the workbench. Click another pane or sidebar directly to change focus. With the keyboard, press F6 to focus the workbench and Enter to return to the terminal. Ctrl+] goes to the running program. Switching back to a worktree restores input to its selected terminal. With no open tabs, a worktree with exactly one reported top-level agent can open it directly. Closing a tab or quitting leaves sessions alive.

With subline-terminal, Shift+Enter inserts a newline at prompts that accept bracketed paste. On the alternate screen this fallback is limited to recognised chat programs. Programs using the kitty keyboard protocol receive the distinct key. Other programs may still treat it as Enter. To turn off the fallback, disable **Newline with Shift+Enter** in the terminal's **Programs** settings.

All windows attached to a session send input to the same PTY and see the same output. Its size can change when another window attaches, resizes or types. When the shell exits, its tab closes. If it had focus, input returns to the workbench. Press Enter or click to type into another terminal. If the connection fails or another window removes your project while you type, input pauses until you click or press Esc. After a daemon disconnect, reopen the session from Agents.

Inside the focused terminal, applications requesting mouse tracking receive cell-based clicks, releases, motion and wheel events according to their terminal modes. Otherwise the wheel scrolls terminal history. Typing returns to the latest output. You can also scroll another terminal's preview without focusing it. Touch works when the outer terminal converts gestures into mouse reports. Pixel mouse mode, pinch and direct multitouch are unsupported.
