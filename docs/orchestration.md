# Local task orchestration

A task belongs to a worktree. Each attempt is a run in a fresh subline-terminal session. Multiple tasks can share a worktree. A task can have only one current run awaiting launch, working or under review.

When started inside a local terminal session, the member appears under the calling session. It reports working at launch, waiting for an unanswered question, working again when the member receives the answer and done on submission for review. The session note contains the task number. Questions and evidence stay in the task view. A missing terminal connection does not undo a task update.

The workbench resolves the member's task number to its goal locally. The member brief asks for a short working title when the work changes. An explicit status note takes the place of the goal in the tab and workspace until the next report.

Open **Agents** with `2` to see the active worktree's tasks above its sessions. Tasks with unanswered questions come first. Open a task in a centre tab to read its questions, delivery status, evidence and earlier attempts. This history is read-only. Leads can make decisions in the inbox or use the CLI even with the TUI closed.

![A question and a report awaiting review in one worktree](images/tasks.png)

## Lead inbox

Press F6 to leave terminal input and `i` to open **Inbox**. You can also click **Inbox** in Agents or the footer. The list includes collapsed projects and worktrees outside the visible sidebar. An isolated window includes only its own projects. Use the arrow keys or `j` and `k`, then Enter, or click a row. A dot marks an item you have not opened in this window. The button counts pending questions and reviews plus unread delivery notices. Reading a question or review leaves the decision pending.

| Item | Available actions |
| --- | --- |
| Question | `r` replies to this question. Two questions from one member have separate rows. |
| Review | `d` opens a read-only view of the entire worktree. Use Tab to switch between files and patches, Esc to return. Other members' edits can appear here. Reopen the view for a fresh listing. |
| Local preview | When a report includes a preview, `b` shows the browser destination. Check the full URL, then press `o` to open it or Esc to cancel. |
| Review decision | `a` accepts the report. `x` requests changes by retiring the run with your reason. Check the old process before starting a new run. |
| Undelivered or unconfirmed reply | A member stopped before receiving or acknowledging a reply. Inspect the question and answer here. The entry leaves the inbox on reassignment and stays in the task history. |

Write a reply or decision note. Enter inserts a newline. Use PgUp and PgDn to read the request while editing. Ctrl+S shows the confirmation step, then Enter submits. Esc returns to editing. To discard a non-empty draft, press Esc while editing and then Ctrl+D. If another window answers first or replaces the run, the draft stays available and cannot be sent to its replacement. A terminal waiting for input alone creates no decision. No inbox action types into a terminal.

Esc returns from the item to the list and from the list to the previous workspace. Select a terminal explicitly to resume typing there.

## Lead commands

From the checkout, run `./slc task --help`. The following example assumes the first task, run and question in a new database. Use the IDs printed by each command. Add `--repo DIR` to `new` or `list` to select another worktree.

```sh
./slc task new 'Keep focus on the active tab after closing its neighbour' \
  --owner tabs --files 'src/workspace.rs and src/tests.rs' \
  --expect 'Report the failing case and test result' --request tabs-1
./slc task start T1 --request tabs-run-1 -- PROGRAM ARG
./slc task list
./slc task inbox
./slc task show T1
./slc task reply Q1 'Keep the same tab selected'
./slc task show T1
./slc task accept R1 'Verified the regression test and the keyboard behaviour'
```

Replace `PROGRAM ARG` with a trusted local member program and its arguments. The launcher uses a compatible local daemon and can [start it on demand](packaging.md). The program receives the assignment as its final argument. Use a standalone `'{brief}'` argument to choose another position. The brief includes the goal, worktree, scope, expected evidence, IDs and exact commands. It is visible in process arguments, so keep secrets out of it.

`slc task inbox` lists pending items for all worktrees in the task database, including projects outside the current window. Add `--repo DIR` to select one worktree.

## Following events

An event tells the lead what changed while it was away. The inbox shows what still needs attention. To use both, take a cursor before reading the inbox. A change during the read may appear in both. Check the current task before acting.

```sh
slc task watch --after now --json
slc task inbox
slc task watch --after 42 --timeout 60 --json
```

Replace `42` with the returned `cursor`. Each call returns up to 256 events in ascending sequence order. Save the last cursor after processing the batch. Reuse it with the same database and filter, including after a restart. Reading never acknowledges a message. Omit `--after` to read from the beginning of the recorded history. Use `--repo DIR` to select one worktree. Switching filters can skip earlier events in other projects.

The default timeout is zero seconds. An empty batch prints `timeout` and the cursor, or returns an empty `events` array with `timed_out` set to true. This is a successful read. Each event gives its sequence, kind and task ID, plus the run or question ID when applicable. Use `task show` to read the content. The history starts when the first upgraded writer opens the database. There is no reconstruction of earlier transitions.

## Dependencies and follow-up work

When the last prerequisite is accepted, a `ready` event identifies the waiting task in its own worktree, even if the approval happened elsewhere. A task created with every prerequisite already accepted is ready at creation. Its only initial event is `create`.

```sh
slc task new 'Check the combined changes' --after T1,T2 --request integration
slc task list --ready
slc task follow-up R1 'Extend the focus test to two windows' --request two-windows
```

Dependencies refer to earlier tasks, even across worktrees. A submitted report still needs the lead's acceptance. A stopped attempt keeps its dependants blocked until its replacement is accepted. `task list` and the task tab show the prerequisite IDs and states. `task list --ready` lists only unstarted tasks whose prerequisites are satisfied in the selected worktree. Check a stopped run separately before retrying it. Nothing launches automatically.

A follow-up creates a new task in the accepted run's worktree. It inherits the owner, file scope and expected evidence unless you override them. Use the new task ID with `task start` and a trusted program. The new member reads the source goal, result, evidence and acceptance note through its own `context` command. It receives no earlier questions, credentials or terminal input. The new run has its own session. A dependency alone shares only IDs and states.

## Member commands

Use the command prefix provided in the first prompt. It includes an absolute executable and a per-run `--via` socket. The socket works for descendants of the launch supervisor even when a shell filters environment variables. It lasts for the member process's lifetime. Shells that preserve the session environment can also use the following form.

```sh
"$SUBLINE_CODE_BIN" context --run R1
"$SUBLINE_CODE_BIN" ask 'Which tab should retain focus?' --request focus-1
"$SUBLINE_CODE_BIN" wait Q1 --timeout 60
"$SUBLINE_CODE_BIN" ack Q1
"$SUBLINE_CODE_BIN" finish 'Preserved selection' --evidence 'Added and ran the tab focus regression test' --request final
```

A reply stays in SQLite until read and remains available for repeated reads. The member must call `wait` to receive it. Repeat after a timeout. The CLI records delivery after writing the answer to stdout. Use `ack` after reading it. Every question must be acknowledged before `finish` can submit the result for review. There is no automatic wake-up or terminal input injection.

## Local browser previews

A member with a running development server can attach a URL to its report.

```sh
"$SUBLINE_CODE_BIN" finish 'Updated the form' --evidence 'Checked keyboard navigation' --preview 'http://127.0.0.1:3000/form'
```

Use `http://` or `https://` with `127.0.0.1`, `[::1]` or `localhost` and an optional port. Use at most 2048 visible ASCII characters and percent-encode spaces or non-ASCII text. Leave out credentials and private tokens. The full address is stored with the report and appears in task history. Links in ordinary text have no browser action.

From a lead shell, `slc task preview R1` prints the address for a pending review. To open it in the default browser, run `slc task preview R1 --open`. This uses `xdg-open` on Linux and `open` on macOS. Opening a page leaves the review pending.

The browser connects from the lead's machine, using its own cookies and settings. Check that the intended server still owns the port. Another process can take the port, and a page can redirect elsewhere. Opening a URL can change local application state. The workbench reports immediate launcher errors. A successful handoff does not verify page loading. The workbench does not start servers, forward ports or retain a member's browser state.

## Handing off a live tab

Use a live tab when the reviewer needs the current page, including unsaved form values or scroll position. Start a local server independently if the page needs to keep making requests after the member exits. Use [session ports](ports.md) to find candidate ports and check which service owns them.

The member runs these commands with its assigned prefix. Replace the URL and selectors with the page under review.

```sh
"$SUBLINE_CODE_BIN" browser open 'http://127.0.0.1:3000/form'
"$SUBLINE_CODE_BIN" browser fill '#name' 'Review example'
"$SUBLINE_CODE_BIN" browser click '#next'
"$SUBLINE_CODE_BIN" browser screenshot member.png
"$SUBLINE_CODE_BIN" finish 'Prepared step two' --evidence 'Checked initial values' --tab --request final
```

- Each run can have one live tab in its own temporary Chrome or Chromium profile. `browser url` prints its current URL. `browser close` ends the private browser before submission. Use only trusted local pages. A page can contact other servers and observe entered text. Keep secrets out of URLs, arguments, test fields and screenshots.
- Selectors use the first matching element in the top document. Filling an input or textarea dispatches input and change events. A DOM click may have side effects. Pages requiring trusted physical input may ignore it. Screenshots save the visible viewport to a new PNG file and never replace an existing file.
- Choose `--tab` or `--preview URL` at submission. After a successful `--tab`, member commands can no longer control the browser. The review records the origin (scheme, host and port) and a unique tab instance. Paths, query strings and fragments stay out of the stored address.
- In the pending review, press `b` then `o`. The lead can also run `slc task preview R1 --open` or `slc task preview R1 --screenshot lead.png`. Without a flag the command prints the submitted origin. Activation asks the window manager to show the original tab. The page is live and may change. A closed tab, a different origin or a lost owner prevents handoff. There is no automatic navigation or replacement.
- Accepting or stopping the run ends its private browser and removes the temporary profile on normal shutdown. Save any needed screenshots first. This feature cannot restore a tab after a reboot.

Use a local Chrome or Chromium installation with its normal sandbox. Set `SUBLINE_CODE_BROWSER` to an absolute executable path if automatic discovery fails. Set `SUBLINE_CODE_BROWSER_HEADLESS=1` before launching the member for screenshot-only review without a visible window. The [driver](../src/tasks/browser/driver/README.md) uses a private pipe and opens no debugging port.

## Recovery and review

- Use a unique `--request KEY` for each write you may retry. The same caller can repeat identical input with the same key. The store commits the operation and its receipt together. A repeated start never launches a second process. Reusing a key for different input fails.
- `starting` means registration is pending or the launch could not be confirmed. If the terminal connection fails after a launch request, the CLI briefly checks whether that same run registered. It never repeats the creation request. `running` means a member registered. Neither state proves the process is alive. Check the actual session and working directory before reassigning. Session numbers can be reused.
- A known launch failure or an observed exit without a report leaves the run `stopped`. An explicit rejection invalidates an unused launch ticket. A lost response leaves registration possible even after the three-second check. Silent sessions never trigger automatic retries.
- Check the **Member process** line in `task show` or the task tab before reassigning. An active supervisor has yet to confirm exit. An ended direct command can still have background jobs. Older sessions, missing evidence and a lost supervisor can leave the status unknown. Verify the session and any remaining jobs separately.
- Review the changes and evidence before using `task accept R1 'NOTE'`. This closes the task. To request changes or retire a stalled run, use `task stop R1 'REASON'`. **Stop revokes the binding and leaves the process alone.** Check for unfinished edits and end the old process separately as needed. Start the same task again with a new request key. The replacement can read earlier decisions and evidence through `context`. Old runs cannot report on the replacement.

## Storage and trust

The Rust library in `crates/orchestration/` owns the state transitions and SQLite transactions. The CLI handles launch and supervision. Subline-terminal owns the terminal sessions. The TUI reads the same database. The library has no terminal or UI dependencies.

The database is `tasks.sqlite3` under `$XDG_STATE_HOME/subline-code` (default `~/.local/state/subline-code`) on Linux or `~/Library/Application Support/subline-code` on macOS. To isolate a run, set `SUBLINE_CODE_STATE_DIR` to an absolute private directory with mode 0700 for both the CLI and TUI. Worktrees are identified by canonical directory paths.

SQLite stores assignments, questions, answers, evidence, decisions and request receipts. The launcher exchanges a single-use ticket for a member credential at registration. Only fingerprints of these credentials are stored in the database. Terminal buffers and full transcripts stay outside it.

Use trusted programs under one local OS account. The binding checks prevent accidental cross-run writes. Anyone with direct access to the database or an unbound lead CLI can change task state. File scope is guidance for the member. The launcher provides no filesystem sandbox.
