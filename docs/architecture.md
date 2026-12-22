# Workbench architecture

The main interaction is switching between projects, reading a lead session and giving it input. The same person may keep a second window on a diff or file. The workbench runs in a UTF-8 terminal on Linux and macOS. Mouse and touch support depend on the input reports the host terminal sends.

## Interaction design

Users often need to read a conversation alongside a file or patch. Follow desktop GUI conventions within the terminal grid. Put recurring tools in tabs, keep related information visible together and give each action a labelled click target. Keyboard shortcuts provide a second way to use those controls. When space runs out, keep the same actions reachable through a compact layout.

In narrow sidebars, padding hid the ends of branch names and file extensions. Workspace and Files use one column per level and shorten long labels in the middle, measuring whole graphemes in terminal cells. The tree lines account for siblings outside the viewport. Clicks and selection still refer to the original entries.

Changes builds its tree from Git paths. Reading the current directory would lose deleted files and paths that only exist in a commit. Both views use the original report indices for opening diffs. Each worktree caches the visible rows until a Git report, fold or view changes. Navigation follows the displayed order and maps a hidden selection to its folded ancestor.

Workbench preferences belong to the user across projects. Keeping them outside layout snapshots lets an existing tab retain its own wrap and scroll position. The settings dialog previews changes in the current window, captures input while open and restores both the preferences and temporary colour palette on cancellation. Apply checks for an intervening edit and replaces the settings file atomically. Shortcut labels used to crowd out controls in narrow windows. Showing them is optional, and the settings button has a reserved position.

The outer terminal cannot see the keyboard mode of a program inside a workbench pane. For Shift+Enter it passes a distinct key to the workbench. The workbench uses the attached screen's keyboard and paste modes and the foreground program reported by the session service. The same protocol helper handles a direct terminal prompt and a nested prompt.

An OSC 8 label can hide the path to an image. In a local Subline Terminal window the workbench forwards local file links from unobscured, attached screens when the protocol crate recognises the image extension and validates the URL. A redraw may replace just part of a label, so each cell carries its own link. The terminal checks the location and decodes the file for previews. The workbench does not open the file.

Click targets can overlap, for example where a close button sits inside a tab. Hover and press feedback use the same ordered rectangles as input dispatch. A short highlight survives taps whose press and release arrive together. Movement within one target does not require another workbench draw. The terminal still receives movement reports when the attached program requests them.

An open settings dialog leaves the underlying terminal colours visible. The same renderer resolves the default text and background for attached sessions and previews. A separate terminal theme is independent of workbench theme changes. Explicit application colours and image identifiers pass through. A popup can cut through a double-width glyph at either edge. Clear the exposed half before drawing the popup so the terminal receives the entire border and can restore the original glyph when the popup closes.

The graphical terminal gives the workbench the full window when launched with the slc button. Workspace actions belong at the top of the left panel and tools for the current view at the top of the right panel. If either panel later needs more groups, a narrow vertical selector beside that panel can switch groups without adding another row across the window.

Activity marks occupy one cell so their animation leaves text and click targets in place. The workbench and terminal share the frame sequence and styles in the protocol crate. Each client samples elapsed time locally. Working sessions use a moving mark. Sessions waiting for input keep a question mark so the signal remains distinct even with motion disabled. Each text effect samples the centre of each grapheme in display cells. It changes only foreground colours, preserving wide glyphs, text selection and pointer targets. An inherited state animates the state label and leaves the parent’s report still. The workbench schedules a redraw at the next frame boundary only when a moving mark or a tinted character survives clipping and overlays. The terminal advances one step per existing window tick. No animation events travel through the daemon.

The old status bar repeated both periods for each service, leaving less room for actions. The summary now shows the more heavily used period. The details panel uses the reset timestamps already present in the local snapshot. Its clock follows the local time zone at each reset, including daylight saving changes.

## Ownership

| Location | Responsibility |
| --- | --- |
| `src/main.rs`, `src/app.rs`, `src/app/` | Startup, event loop, window state, actions and commands, one file per area |
| `src/ui.rs`, `src/ui/`, `src/widgets/`, `src/pointer.rs` | Workbench layout, shared controls and pointer input |
| `src/overlay.rs`, `src/pages.rs`, `src/pages/` | Dialogs over the window and the kinds of tabs |
| `src/cli.rs`, `src/cli/` | Command line, one file per command family |
| `src/background.rs`, `src/state_file.rs`, `src/settings.rs` | Background readers, private files and preferences |
| `src/catalog.rs`, `src/registry.rs`, `src/discovery.rs` | Shared project membership, change detection and Git discovery |
| `src/changes.rs`, `src/changes/` | Git status, patches and changes to the index and files |
| `src/branch.rs`, `src/branch/` | Where a branch stands, its remotes, waiting merges and rebases, and the Git commands of the branch tab |
| `src/files.rs`, `src/files/`, `src/quick_open.rs`, `src/search.rs`, `src/find.rs` | File tree, previews, opening files by name, searching their contents and finding text in a page |
| `src/project_settings.rs`, `src/project_settings/` | Settings of one project, approvals and their page |
| `src/add.rs`, `src/create.rs`, `src/include.rs`, `src/setup.rs` | Creating a worktree, copying ignored files, the setup session and starting an agent |
| `src/remove.rs`, `src/remove/` | What a removal would lose, and the removal |
| `src/cleanup.rs`, `src/cleanup/` | Proposing worktrees to remove and removing several |
| `src/listing.rs`, `src/facts.rs`, `src/labels.rs` | The order, groups and filter of Workspace, what Git says about each worktree, and the user's names and notes |
| `src/automation.rs`, `src/automation/` | Automations: definitions, schedules, the scheduler and its timer, runs, their supervision and page |
| `src/workspace.rs`, `src/dock.rs`, `src/sync.rs` | Worktree tabs, splits and refresh of visible content |
| `src/sessions.rs`, `src/live.rs`, `src/daemon.rs` | Protocol client, session metadata, snapshots, input and local startup |
| `src/agents/` | The known agents, the dialog for a new session and resuming a conversation |
| `src/keys.rs`, `src/keys/` | The table of keys with the place where each is heard, `keys.json` and the page that changes them |
| `src/quick.rs`, `src/quick/`, `src/shell.rs` | Quick commands, their approval and quoting |
| `src/transcript.rs`, `src/transcript/` | Reading a conversation record as turns |
| `src/past.rs`, `src/past/` | The index of all conversations, searching it, tokens and prices |
| `src/before.rs`, `src/before/` | Sessions that were open before their daemon ended, and opening them again |
| `src/usage.rs`, `src/usage/rollout.rs` | Local usage reports, expiry and optional status line input |
| `src/resources.rs`, `src/resources/` | Processor, memory and disk use, ending processes and the alert for a shortage |
| `src/logs.rs` | Failures and the place of a panic, in the log format of the protocol crate. A message about the user's own input may quote it and is not logged. |
| `src/tasks.rs`, `src/launch.rs`, `crates/orchestration/` | Task commands, launch supervision and SQLite state transitions |
| `src/service.rs`, `src/notify.rs` | Commands that the user's service manager runs, and messages to the user through the terminal's `push` |
| `src/phone.rs` | What may be started from a phone, and the start, for the Telegram bot and for the page of `subline-terminal serve`, which runs `slc phone`. |
| `src/telegram.rs`, `src/telegram/`, `crates/connectors/` | The user's way in from a phone. `turns.rs` keeps the message about an agent's work, `files.rs` moves files. The crate speaks a service's interface through `curl`. |
| `src/forge.rs`, `src/forge/`, `crates/forge/` | Links, issues and pull requests, and the changes a user sends to them. The crate runs `gh` and `glab` and parses their answers. |
| Sibling terminal checkout | Protocol crate, daemon, PTYs, terminal rendering and the graphical slc button |

The desktop compositor is optional. A standalone terminal can run `slc`. The graphical integration starts `slc --window` for each local window and remembers its host session by ID. A second set of pane controls made it unclear which layout a click would change. The host hides its own list and splits until the user returns to the terminal.

Reading conversation records, starting programs and sending input follow [one set of limits](boundaries.md).

## Adding a feature

A feature lives in its own module. It joins the workbench with a line in each list or match below. The compiler reports a match that misses a new variant.

| To add | Write | Join it in | Example |
| --- | --- | --- | --- |
| A command line command | A `cli::Command` with its usage, notes and `run`, in a file under `src/cli/` | `COMMANDS` in `src/cli.rs`, which is also the top-level help | `src/cli/ports.rs` |
| State of the window | A struct in the feature's module | One field of `App` in `src/app.rs` | `app::tools::Tools` |
| An action | An action enum with `run` and `keeps_terminal`, in a file under `src/app/` | One variant of `Action` and its arms in `src/app.rs` | `FileAction::Wrap` in `src/app/files.rs` |
| A command a person can choose | An `app::Command` constant with its id, name, place, bindings, help row, action and `available` | `ALL` in `src/app/commands.rs`. Keys, the help page and the page of keys follow. Menus and buttons use the constant's `name` and `key()`. | `files::WRAP` in `src/app/files.rs` |
| A key of a dialog, or of a page with keys of its own | A line in `src/keys/dialogs.rs` with its id, name and bindings | The code that hears it asks `keys::notes::SEND.pressed(&key)`, and a button prints `keys::notes::SEND.key()` | `notes::SEND` |
| A dialog | A type that implements `overlay::Overlay`. Open it with `app.overlay.open`. | Nothing else | `usage::Details`, and `catalog::ask_to_remove` for a confirmation |
| A tab kind | A file under `src/pages/` | A variant of `Page` and one line in each match in `src/pages.rs`. To survive a restart, also a kind in `src/pages/saved.rs`. | `src/pages/diff.rs` |
| A setting | A `settings::Setting` constant in the feature's module | `DECLARED` in `src/settings/declared.rs`. The settings page and file follow. | `files::WRAP` in `src/files.rs` |
| A background reader | A `background::Job` with its pace, what it reads and how the result applies | The list in `Updates` in `src/sync.rs` | `sync::FileJob` |
| A private state file | A `state_file::StateFile` constant with a size limit, used through a `Directory` | Nothing else | `usage::CACHE` |

Use the text field, list, filterable list and confirmation in `src/widgets.rs`. Never read a file, run a program or wait on the input thread. Use a background reader.

Users can change every key of the table, so never compare a letter or print one beside it. A test looks for that. The `place` of a command says where its key is heard. Two commands of one place cannot have the same key, and another test checks the defaults. The list with the focus hears a key before the page in front, and the page before the window. A command whose `action` returns None leaves the key to the next one. Leave `bindings` empty for a command without a key, and a user can still give it one. A new kind of page or dialog gets a line in `places!`, and in `typing` when characters go into a text there. The id is what `keys.json` stores, so keep it when the name changes. Enter, Esc, Tab, the arrows, Ctrl+C and F6 are the same everywhere and stay as written, as do Space on a selected row and the keys that edit text. `available` decides whether to offer a command. Its key can still explain what is missing.

Put tests in `tests.rs` beside the module and start them with `use crate::testing::*`. It has a window to draw into, keys, clicks and sessions.

## Shared data and local views

- Usage windows belong to the CLI account and can span projects. A background reader checks up to eight recent session files, reading at most the last 256 KiB of each for rate limit events. The optional status line command atomically replaces a separate file containing only validated usage figures and reset times. The workbench never needs credentials or a provider connection.

- Each window reads the same list of project roots. Changes use a directory lock and atomic replacement. A Git worktree belongs to the main checkout's project. The most specific matching root owns a live session. A lead running in a common parent folder can therefore coexist with sessions in each child project.
- A shared tab bar made it hard to tell which pane a tab would replace. Each leaf of the dock identifies a pane by its visible tab. All tabs in that pane refer to the same index. Selecting a tab updates the leaf and its siblings together. Rows in the tab bar use global indices so pane changes preserve each tab's terminal, file and scroll position. Overview and a window too small for the split show a combined bar without changing pane assignments.
- Each worktree keeps its tabs, layout, focus, sidebar and scroll position in that window's memory. A [window layout](layouts.md) persists resource references and view settings under a private key with one writer. A missing checkout can return later. Saved terminal tabs remain detached until an explicit attachment checks the program identity before and after the daemon resolves the session name.
- The daemon already exposes the PID of each session program. A local workbench checks the daemon peer, process parent, boot identifier and start time to distinguish respawns from a daemon hot restart. A background scan maps [listening TCP ports](ports.md) to those same process trees. No service discovery request goes to a listening socket.
- Different repositories can contain the same relative paths, and one file can have staged, unstaged and committed edits. Selections and diff tabs use both the section and the path relative to the selected root. The Git worker runs inside each direct child checkout of a non-Git folder and discards results when membership changes. A failed status query affects only that checkout. Committed patches use the merge base and head object IDs from the same comparison that produced the listing.
- Diffs used to be lines of text with a row number as the position. An agent that edited files while the user read made the text jump. `changes::patch` now parses the output of Git into files, hunks and lines, and `diff` keeps the reading position, the cursor and folds by content. The Git worker parses and highlights, then the window draws only the visible rows. Row heights are measured only near the viewport, so 50,000 lines scroll like 50. When the output is the same as before, the worker stops there. Counting added and removed lines reads the changed files in full, which takes seconds with one of 100 MB, so a worker of its own does it.
- A history can have 500,000 commits, and `git log` in topological order prints nothing before it has read them all. The history page therefore takes the order of commit dates, which starts at once. `changes::stream` holds Git back through a full pipe when the list has enough rows below the selection, and ends it when the page is hidden. The graph finishes each row as it arrives and drops a line to a parent that came before its child, which a wrong clock can cause. Blame uses `--incremental` in the same way. It gets the text on its input, because an agent may write the file between reading and asking.
- Questions to the user live in one private file of the state directory (`src/decisions/questions.rs`). Windows and `slc ask` change it under the lock of the folder, so the first answer is the only one. They are kept apart from the task database, because a lead can ask without any task.
- Permission requests stay in the session daemon, which owns them. `src/decisions/requests.rs` follows them on a connection of its own and keeps no copy on disk. It compares the whole request again before it answers, because the number alone does not tell that the contents are those the user read. The task database records only that a worker's request exists, a mark of its contents and whether the lead has read it. A lead that approves an earlier number after a restart of the daemon therefore cannot hit another request.
- Review notes live in the state directory, in a private folder for each worktree. Windows and `slc notes` change the file under a lock, starting from what is saved. A note on the new side is looked up in the working file by its code and the lines around it. A note on removed lines quotes history, so it stays as written. The same code in another place is not taken for it: a note moves only with a nearby line that tells the place apart, or when its code never had a copy. Otherwise a note on `return None;` would jump to the next function when its own line is deleted.
- Everything the workbench types into a session goes through `src/typing.rs`: notes, selections, quick commands, a lead's line to a worker, the line that wakes a lead, the one that continues after a usage limit and a line from a paired phone. Other parts reach it for a line of their own through `src/tasks/into.rs`. It holds the session's input, checks that the same process still runs there and asks nothing, and pastes the text. Before Enter it waits until the text shows on the screen with nothing in front of it, and checks the session again. An agent has to be in front then. The daemon names a program by what its session was started with, and a wrapper can go on as a shell after its agent. So `src/typing/front.rs` looks at the leader of the process group in front. When that is a shell at its prompt, nothing is typed for an agent, also when one runs in the background. A shell that runs a script may be a wrapper with its agent in front, so it passes. On another machine the name has to do. Session numbers start over with the daemon, so the process decides, or the name for a daemon on another machine. The daemon refuses the hold when there is a draft. It guesses a draft from the keys, and a hot restart hands that over. Text recalled from a history is not known to it, so the screen has to show that nothing stands in front. An agent folds a long paste into a line such as `[Pasted text #1 +20 lines]`, which counts as showing it. When an input box shows only the end of a long text, a draft in front of it cannot be seen there. A program that does not mark pastes would take each line as a command, so it gets nothing. Only a quick command chosen for a shell runs there. The shell's prompt stands in front of it, so any output after the text counts as showing it, and a password prompt, which shows nothing, gets no Enter. Its text goes in as `Act::Paste`, which the daemon counts as a draft until it is sent, also in a shell that does not mark pastes. A shell that does not mark pastes gets a single line, or several when Enter follows. A fixed line that cannot be sent is taken back. What the user chose to send stays in the input, and the message says so.
- Continuing after a usage limit is `src/after_limit.rs`. `src/transcript/last.rs` reads the end of the record for the time of the reset, and one helper process serves every session it is on for, so it works with no window open. The helper marks the line as sent before the first key. A crash can lose the line and cannot send it twice.
- Agents change a repository while its list is on screen. Staging sends paths and sections to one thread, which reads the status again and skips entries that no longer apply. It uses `update-index` and `checkout-index` with NUL-separated paths, because a pathspec for a deleted file also matches a new folder of that name. These commands run without a terminal, so a filter or credential helper cannot draw a prompt over the workbench. A question that comes up while a terminal has the keyboard waits in the panel.
- Git reads the index again after a pre-commit hook, so files staged by an agent in those minutes join the commit. The commit tab compares the index with the list on screen before it starts Git, and compares the new commit with that list afterwards. A copy of the index through `GIT_INDEX_FILE` would keep such files out, but it was given up. Its absolute path reaches every program a hook starts, and a test that ran `git reset` in a repository of its own emptied the copy, so the commit deleted all files. A killed window would also leave the changes of hooks out of the real index. A commit runs in its own session without a terminal, and cancelling ends that process group. Drafts are kept by checkout path in `commit-drafts.json` in the state directory, where the newest edit wins.
- A task of the branch tab carries the snapshot the user saw. Its thread reads the repository again and does nothing if the head, the branch, the commits to replace or the files to lose are not the same. A push names the commit by hash, not the branch, because an agent may commit between the click and the push. That rules out `--set-upstream`, so the first push writes `branch.NAME.remote` and `merge` itself. A force push has a lease on the shown commit. Git ignores `--force-if-includes` when a lease names a commit, so the snapshot compares the lost commits with the reflog of the branch. Without a reflog all count as foreign. The reflog cannot tell a colleague's commit that was pulled and then dropped by mistake, so commits by another author count too. They get a question of their own. Git has no expected value for `rebase`, `merge`, `switch` and `--abort`: these name the other side by hash, but an agent that switches the branch in the instant after the comparison is not noticed.
- The timed fetch holds a lock on `slc-fetching` in the common Git directory, and tasks of the branch tab that reach a remote share it. Two commands that update the same remote references make one fail, so a waiting task writes into the file and the timed fetch stops.
- The daemon owns the lifetime and screen of each terminal. All attachments share input, output and PTY size. The first click focuses a terminal. Attach after layout so the PTY gets the current pane dimensions. Pause input if the selected project or session disappears.
- Closing a window can leave a detached workbench session. The association between window and workbench lives in the window process. A new window can start a new view.
- Wheel events used to change the worktree or the selected file, which could also redirect input. Lists keep a separate viewport. The drawing pass supplies its bounds, and keyboard navigation resumes following the selection. A focused terminal uses the daemon's per-client scroll offset. Previews request history by session ID and discard replies for earlier offsets.
- A shell can leave a project without ending its session. An open tab keeps its session in that worktree by ID in this window. Other sessions follow directories and parent links. A confirmed exit closes the matching tabs without transferring input to another session. An unexpected disappearance still pauses input.
- An ordinary nested shell can supply a parent’s displayed state. The session feed retains the source ID so a click opens the right session across worktrees. Recent output can expire without another daemon update.
- Shell creation leaves name allocation to the daemon. The workbench resolves the assigned name to its session ID while still attached, following renames and stopping on exit. Tabs and input use that ID. Labels use the session's own report even when a descendant supplies its displayed activity, so a question cannot rename the lead.

## The list of worktrees

An order that follows what agents do would move a row under the pointer. `src/listing.rs` therefore keeps the rows as they were last placed and makes a new order only when the pointer is outside the list, no dialog or filter is open and the last input is two seconds old. A choice of the user applies at once. Rows of sessions still come and go. The event loop therefore handles waiting input before it takes news from sessions, so a press meets the frame it was made on, and a press and release on one line is a click even when another row is there by then. A new worktree joins its project without moving the others, and one that is gone leaves. The line with details is there before anything is known, so an answer of Git never moves a row.

A finished session counts as a new result until its terminal was in front in this window or somebody used it. The daemon alone cannot tell, because it keeps the state until input. Plain output is no result, or every running program would leave a mark.

`src/facts.rs` reads one worktree with `git status` and asks which default branches contain its head. Only rows on screen are read, or all when merged ones are left out, a few at a time and seldom where Git is slow. While nothing changes in a worktree the time to its next read doubles, up to two minutes on screen in a window nobody uses and fifteen minutes for one out of sight, and a branch at the same commit needs one or two Git commands instead of five. Each read has ten seconds. A folder that does not answer is left alone until it does, so a network disk that hangs stops only its own facts. A branch that is still at the commit it was made from is contained in the default branch, too, so its reflog decides whether it had anything to merge.

Names, notes, the order within a project and the time of the last use live in `worktrees.json` in the state directory, by path. Windows send changes rather than the file, so two of them do not undo each other. A visit counts after five seconds, or walking through the list would change the order by last use.

Cleaning up uses the look of a single removal for each worktree and keeps its report. `remove::run` compares it again right before the removal, so work that appears after the question stays. What would lose something needs its own question, with the losses named. The list of a window has no worktrees without a folder, so the page asks Git for those. An empty or missing parent folder can be the place of a disk that is not mounted, so such a worktree is shown and left for the user to select.

## Agent coordination and visibility

A read-only task list still asks the user to spot delays, judge evidence and combine reports. Each additional worker increases that burden. That work belongs to the lead. The user should be able to judge the result from the lead conversation alone. The lead explains verified outcomes and material risks and asks for decisions only when necessary.

Workspace lists projects, worktrees and live agent sessions. The daemon can identify a foreground agent before it has reported a conversation, and old conversation records can survive a respawn. Workspace uses the foreground program and current reports to distinguish a running agent from a shell with history. Agents opens sessions and conversation records.

A lead in a regular folder can delegate work in a child checkout. Grouping each checkout separately would split the team. [The Workspace tree](../src/agents.rs) follows parent IDs across visible worktrees, skipping intermediate shells. The lead's worktree owns the row. Opening an agent still uses its session ID to find its own worktree. Each window remembers expanded teams by lead ID while the session is live. The workbench never polls the task database. A lead can use `task inbox`, `task watch` and `task show` with the workbench closed.

A waiting worker can change the lead’s displayed state before the first row is drawn. Workspace retains only the IDs, parent links and names of linked runs for the expandable tree. The subscriber removes worker sessions and their descendants before port discovery, activity projection, conversation grouping and layout restoration. The launcher reserves `slc-worker-R<digits>` with an optional numeric suffix added by the daemon. It also recognises the older `slc-member-R` prefix. The subscriber remembers those IDs for as long as they remain present on that connection. A fresh connection cannot infer membership from a renamed session alone. Access controls remain the responsibility of the task commands and the daemon.

Bound workers can query their own assignment and the state and accepted results of their direct children. The lead commands remain available to an unbound CLI. Routing questions to the lead is a collaboration rule in the assignment brief. It does not restrict a program’s access to other communication tools.

## Default open, explicit restrictions

A model can often choose a better way to use a tool as its capabilities improve. A hard-coded sequence or a list of approved sites freezes assumptions about today's tasks. Give agents general operations within the user's assignment. Keep restrictions explicit, tied to the reason for them and easy to revisit. The lead handles routine decisions and brings consequential choices to the user.

A task can span a local development server and a staging deployment. The same [browser commands](browser.md) work across HTTP and HTTPS origins without a per-site prompt. Page content supplies evidence and cannot expand the assignment. A fresh browser profile keeps personal sessions separate. The [local-only preference](orchestration.md#browser-previews) follows delegated launches through the worker bridge. The lead can also set it for review.

## Recursive delegation

A worker may discover independent work after the lead has divided the original task. A depth limit alone allows a wide tree to consume many sessions. Each root run shares a budget of 20 worker assignments by default. This adjustable budget manages finite session and compute resources. Revisit or remove it when resources no longer need this protection. The worker chooses the shape of the tree. The lead retains every question and review, and the workbench sees the same conversation at every depth.

A delegation associates a new task with the specific parent run and the original root run. The store checks capacity, creates the assignment, issues its first ticket and records the caller’s request in one immediate transaction. A retry of a child task retains its parent and slot. A replacement parent has a new run ID and cannot take over its predecessor’s children.

A parent could otherwise submit a stale result while a child was still editing files. SQLite triggers require accepted children before submission and retire outstanding descendants when a parent stops. The existing watch stream records these transitions. An observed exit without a report counts as a stop. A lost supervisor alone still requires the lead to check the process.

## Sessions from before a reboot

The daemon keeps no record of its sessions on disk, and slc does not ask it to. A window already receives the session list, so a background reader notes the sessions of its worktrees in a private file about every two seconds. All windows share the file under a lock. The device, inode and change time of the daemon's socket tell one daemon from the next. When they change, the sessions of the old daemon move to the list that is offered. A program that still runs under a socket with another name goes on, and what is known of it moves along.

A session that ends while its daemon goes on is not offered. A shutdown can end the sessions a moment before the daemon, so one that was killed by a signal counts as open for another 30 seconds. An exit with a code below 128 counts as closed at once. Opening takes the entries off the list under the lock first, so two windows cannot start the same conversation twice. Entries that fail to start are put back.

Resuming a conversation goes through the same file. An agent reports its conversation only some seconds after its start, so a window that looked at the reports alone could start it twice. The start happens under the lock and is noted with its session. Whoever comes next finds that session, until its agent ends or reports another conversation.

## Coordination across restarts

Stopping a run revokes access while its command can continue to edit files. Ending the sessions as well is a separate flag, because a stop is also how a lead asks for corrections while it reads what the worker left on its screen. The supervisor holds an exclusive file lock while observing the command and writes an exit marker when the command ends or fails to start. The lock closes on exec. A missing lock without a marker means the outcome is unknown. Each registration has its own observation file because terminal numbers, run IDs and PIDs can all be reused.

A browser preview belongs to one report. Plain links use the desktop opener after a fresh check of the pending review. A [live tab](orchestration.md#handing-off-a-live-tab) needs a stable owner because the worker can exit before the lead reviews it. A separate process holds the private browser pipe and the original target ID. Its local socket serializes commands, including a pause while the worker commits the submission. Each request checks the current registration and run state. The store commits the tab instance and origin with the report in a separate table. An older reader cannot accidentally open a fresh copy of the page.

A run could stay `running` for hours after its agent stopped at a prompt, because only the worker itself changed its state. The lead's own commands now compare the runs with the sessions and record a stall. A resident observer would have to outlive every lead and window for the same result. The supervisor records its process identity, so an ended process is certain without asking the daemon. Whoever looks first writes the row, and a unique index allows one open stall for each run.

A lead that ended its turn heard of nothing, and a loop of short waits costs it a turn each time. The worker's own command could type the line itself, but it often runs while the lead works, and a worker that died runs nothing. A detached helper covers both. It belongs to one lead and ends with the last run, so there is no service to install or to clean up. A file lock keeps it single, and it checks for work once more after it lets go of the lock. The events it covered are recorded before the first key, so a crash can lose a line and never repeats one. Those events stay in the inbox.

A worker may still be running an older executable when a lead upgrades. An immediate transaction adds the later tables to the version 1 database and rebuilds the event log with the same sequence numbers. The format number stays 1, so an older slc keeps working and its writes fire the new triggers. Older readers keep their existing queries. A trigger checks dependencies on run insertion even for earlier launchers. Only a new task may add prerequisites, and each prerequisite has a lower task ID. This prevents cycles without a separate graph traversal.

SQLite triggers append identifiers and the transition kind in the same transaction as each task change. A rolled-back update or replayed request leaves no extra event. Each observer keeps its own cursor. Missing terminal output and an observer's absence do not affect the task record.

## Tab selection and menus

A terminal normally reserves Shift+drag for text selection. Subline-terminal forwards Shift+left click on the first row of an SLC workbench. Other hosts can use the same range operation through the tab menu or keyboard. Multi-selection belongs to the worktree and stays separate from the dock layout. A modified click gives the workbench focus so the next group action cannot type into a shell. Ctrl+W still reaches an attached program.

A menu can remain visible while a session ends or a watched folder changes. Rebuild its choices from the original pointer position before invoking a command. If the underlying paths, tabs or actions have changed, dismiss the menu. Remove tabs in descending index order and refresh the pane mapping once after the batch.

## Explicit artifacts and visual replies

A terminal screen disappears or changes as a harness redraws it. A durable reference needs stable content and the checkout in which it was saved. The [project library](../README.md#saved-artifacts) stores only explicit snapshots and confirmed responses to saved questions. It never scans transcripts, enables plug-ins or copies a worker mailbox. Projects share deduplicated bytes within one user's private state directory. Each lookup, parent link and removal is scoped to the project. A local ID is a reference, never a capability or execution approval.

The library keeps paths as bytes, serialises publication with a SQLite write transaction and checks the content hash when reading. A deletion records unreferenced hashes for collection under the same writer lock. Before publishing new bytes the writer records their hash for cleanup in a separate transaction. Committing the index claims that record. If the process exits during publication, the next open reclaims partial files and unreferenced content. A user who can edit the state directory can change the library. The hash detects mismatches with the index and provides a stable reference for the caller.

A harness can capture all command output. For a local question SLT publishes a short validated link under the session ID while the command holds a lock. SLC draws a button for the active session without selecting a tab or forwarding keystrokes. The viewer handles the review and the command receives JSON. The workbench has no page-specific actions, tool registry or automatic execution of replies.

## External tools

A user opts in by placing executables in their configuration directory. The launcher starts one on a user action with the selected worktree as its working directory. The worktree cannot register tools. The launcher has no knowledge of their storage, file formats or agent capabilities.

## Pictures in a live session

The terminal daemon decodes the program's image output. On an SLT host, the attached pane uses the terminal protocol crate to relay visible pixels and position the cells inside the pane. An inactive snapshot has no attachment for requesting pixels. It shows a marker at the start of a picture. Input follows the usual paste path.

A command with captured stdout cannot draw on its PTY. After checking the attached session ID, SLC holds a lock naming it in the local host's private picture folder. The host can then collect a thumbnail directly from that session. Disconnecting drops the lock. The workbench never parses image paths in terminal output.

## Past conversations

Reading several gigabytes of records for each search would take many seconds, so an SQLite database keeps an inverted index of what the user and the agents wrote. It stores words with their positions and the byte offset of each message, not a second copy of the text. The line that a match shows is read from the record again, which also means that a match in a record that is gone disappears. Letters of Korean, Chinese and Japanese are indexed one by one, because these languages do not put spaces around the words people look for.

An update compares the records by device, inode and size and goes on where it stopped. A hash of the first bytes notices a file that was written again in place. The newest records come first and each part is committed within half a second, so the page can answer while the rest is read. Up to four threads read and one writes. A lock on the folder keeps windows and commands from doing the same work twice. Nothing depends on the index: one that is damaged, of another version or missing is built again.

A deleted message is only hidden in a full-text index until its parts are merged. After a record is gone, the update merges them, overwrites the freed pages and empties the journal, so that no word of it stays on the disk. Gemini CLI and OpenCode change a conversation with each message, and what that replaces waits for ten minutes, because merging a large index takes seconds. A place that exists and cannot be read at the moment keeps what is known of it.

A copied message is recognised by the one before it. Its text alone would not do: "run the tests" is asked in many conversations, and each is a match. The project of a folder is noted while the folder exists, since worktrees are removed after their work.

The same pass collects the tokens of each request. Agents copy earlier lines into the record of a resumed or split conversation, some with new times and session names, so a request is stored under what stays equal in a copy: the message and request number of Claude Code, the turn with the counter of Codex, the message number of Gemini CLI. OpenCode gives copies new numbers but keeps their time, which lies before the start of the conversation they are in. With searching turned off the database holds only these counts.

The edits of a turn become a diff tab of their own kind. The record is read again from the line that starts the turn, because the page keeps only a part of a long record. Hunks of one file are joined in the order of the edits: applying them to each other would need the file as it was, which most records do not have.

## Handing work to an agent

`src/instructions` has one entry for each kind of work, with a built-in text. An instruction has no placeholders. A template that a user or a repository writes could otherwise put a quoted log outside of its quote or leave out the note that it is data. So slc appends the facts itself, in `facts.rs`, and quotes each line of them.

There are two ways, because the results differ. A task needs a session in which the agent can ask, so it goes through the same dialog as the handoff of a conversation. A text for a field needs no conversation. `draft.rs` runs the agent once and takes what it prints.

Nobody watches the second kind, so its rights are fixed there and the arguments and permissions the user set for sessions do not reach it. It runs in an empty folder of the state directory. Both agents read instruction files, hooks and servers from the folder they start in, and their documents do not promise that an option leaves out every one of them. `claude` runs without any tool, server or hook. The user's own settings still count, because the login can depend on them, and hooks that an administrator set cannot be turned off. `codex exec` runs in its read-only sandbox and without the user's configuration, because the servers named in it run outside of that sandbox. Its documents do not promise that it reads no file there. A hostile diff could therefore ask for the content of one, and the user reads the draft before it goes anywhere. An agent is added only after its `--help` shows a way to hold it to reading. A wrapper with another name is not used, since it could drop the arguments.

`given.rs` chooses what a draft is written from. It lists every changed file with its count of lines and shows the changes only up to a limit, because a lock file can be larger than all the rest. Names and contents that look like secrets are left out by a short list. That catches the usual accidents and is no scanner, and the question before the first draft says so. What was given is compared again when the answer arrives. A draft about other changes would look right and be wrong.

A conversation is handed on differently: a handoff passes a text and never a record. The formats of the agents hold signatures, tool names and states that another agent could not honour, and a converted record would claim that it had done the work itself.

## Issues and pull requests

`crates/connectors` has one module for each service through which the user reaches slc. It sends requests and turns answers into its own types, with a named reason for each failure. It knows nothing of questions, sessions or pairing, which `src/telegram/` decides. A second service is a second module with its own types. A common trait would be a guess until then. Requests go through `curl`, as the workspace has no HTTP client and one brings a TLS library with it. The address holds the token, so `curl` reads its options from stdin. Tests run a local server that stands in for the service.

`crates/forge` turns a checkout into a repository on a service, asks for issues and pull requests and names each failure with the command that fixes it. It has no terminal or window. Tests run stand-ins for `gh` and `glab` from `tests/fake`, which note their arguments and print an answer that the test wrote.

One GraphQL request covers all branches of a project. Each project has its own next time in `forge::pulls`, because the reader's shared pace would ask about a quiet project as often as about one with running checks. The last answer is also in the state directory, so a new window has marks at once. Other windows look for a new answer ten seconds after the window that asked, and ask themselves only when there is none. A request limit stops all projects on that host until it ends.

A branch name alone does not identify a pull request. Another fork can use the same name, and a name can be used again after a merge. A pull request belongs to a worktree when its source is one of the remotes or the fork that this branch follows. A merged or closed one also needs to contain the worktree's commit. When its own commit is not in the checkout, the worktree's has to be older than its last change. A stored link comes before both.

The page of one pull request is a request of its own, because threads, steps and what a merge needs are too much to ask for every branch. Logs and diffs have a second reader, so a slow one does not hold the page back. A diff of the service has the same `Scope` as a local one, with the pull request as its set. Git skips it and `forge::requests` reads it again when the newest commit changes.

`forge::act` is the only place that changes something on a service. One change is one run of `gh` or `glab`, with the body on standard input. Only an answer of the service, or a connection that never came about, counts as a refusal. After anything else the change may have happened, so it reads the pull request and looks for it. It does not send again, since a second comment or merge cannot be taken back. A merge names the commit the user saw, and the service refuses another one. The services do not compare the base branch, so it is read once more right before the merge.

A text is saved in the private state folder before it is sent and marked as sent. The mark goes with a refusal, and the text with a success. After a window or a connection ended in between, the next dialog says that the text may have arrived.

An action on the page names a thread or a job by a hash of its identity. A position would point to the next one when an answer arrives between drawing and the click. Whether a change is allowed comes from the service with the page. What it does not allow has no button. When an answer changes the page, the first row on screen that is still there keeps its place.

Squashed commits are on no branch, so the look before a removal would only call them lost. It merges the branch into the main branch in memory, with a temporary folder for the objects. If the result is the main branch as it is, that branch has their changes. The commits stay in the list, because the fact is only as new as the last fetch.

A branch from a fork gets another local name when a remote has a branch of that name or when it starts with the name of a remote. A local `origin/main` would otherwise stand for the real one in every later Git command.

Links are in the worktree's own Git directory. Git moves and deletes it with the worktree, so nothing else has to follow a moved path.

`slc pr watch` keeps its position in the cursor it prints. A file would need a name for each watcher and would lose events when a watcher dies between saving and printing.

## Selecting text

A selection in a file is a pair of positions in the shown text, as a search result is, so it survives scrolling, wrapping and a new width. Drawing records where each part of a line went, and the pointer is looked up there. A new version of the file or the other view of a document has other positions and drops the selection.

Notes and selections share the list of sessions, the preview and the sending. A selection never has Enter typed after it. It is only the subject of an instruction that the user still has to write.

## Resources

Each process counts for one owner. The tree of a session ends where a program with a row of its own begins, so a workbench or a daemon started in a session is not counted twice. Processor time needs two looks. The meter keeps the times of the last one and waits a moment only when it has none.

Linux shows PSS because resident memory counts a shared library once for each process, and the sum over a tree would be too high. The kernel gives PSS only for processes the user may trace. Others show their resident memory and the page says so.

A process is named by its number, start time and boot, and on Linux signalled through a handle taken before that name is checked. A number used again by another program is never signalled.

The first program of a worker is its session and ends only through its lead. A shell that this window runs in is refused too, because the window would end with it.

The alert reads the free memory and the room on the disks every 30 seconds and never walks a folder or a process. A dismissed alert returns at half of what was free then. Without that step a value moving around the limit would bring the mark back all day. Each disk has an alert of its own, so one that was dismissed cannot hide the next. The disks are read apart from the memory, and a folder that does not answer within two seconds is left out until it does, because a file server that is gone can hold a read for ever.

## File views and editing

Long lines used to end at the pane edge with no way to read the rest. File tabs store a source line, a byte position inside a wrapped line, a horizontal cell offset and the wrap setting. A change in pane width recalculates the visual rows from the source position. Horizontal scrolling keeps the gutter fixed and skips partial graphemes.

Older daemons can split a single picture row over several terminal rows on resize. For a standalone image, the workbench checks the placement coordinates and fits the pixels to the available cells. The adjusted grid is used only for display and image transfer. Incoming row updates, mouse input and the cursor still use the original screen.

Opening a file by name must stay responsive in a worktree with hundreds of thousands of files. One thread reads the list from `rg` or `git ls-files` and another scores it in chunks, dropping a query as soon as a newer one arrives. The dialog draws the last answer and never waits for either thread. `rg` comes first because it also covers folders that are not repositories and nested checkouts. A path given in full is checked on disk, so it opens even when it is ignored or not listed yet.

Searching contents belongs to `rg` and `git grep`, which know ignore rules, encodings and binary files. The workbench reads one plain format from both: path, line, column and the line with its matches in colour. It keeps a window of 512 bytes around the first match and skips the rest, so a minified file costs no memory. A full channel holds the program back while the window is busy, and dropping the search ends the program. The search has a tab rather than a dialog because its results are a list to work through. They belong to the worktree and outlive the query field's focus. The **Only in** patterns reach `rg` as rules of an ignore file, because `--glob` also searches a matching file that Git ignores. Those rules rank last, so results that an exception in `.gitignore` lets in are checked against the patterns once more. A saved layout leaves the tab out, since opening a layout never starts a program.

Finding text in a page is separate from the kind of page. A page lends its lines through `find::Text`, with a number that changes whenever they do, and shows a position when asked. The bar, the count and the search on a thread belong to `src/find.rs`. Matches are positions in one version of the text, so marks of an older version are never drawn over newer text. A page of another kind joins by implementing the trait and drawing the marks it is given.

A Markdown file is read and shown as rows of the terminal, with no intermediate HTML. `src/files/markdown/parse.rs` turns the events of the parser into blocks of text once for each version of the file. `layout.rs` arranges them for one width. The parser receives the same cleaned lines the source view shows, so a line has one number in both views. Every row knows the first and last line of the source it shows, which keeps the place when the view, the width or the file changes. Text from the parser is cleaned again, because an entity such as `&#27;` becomes a control character only there. The find bar searches the text of the blocks, so a match can cross a row and never includes markup. Half a megabyte of links or nested quotes takes over 100 ms to parse, so a document above 32 KiB is read on a thread. Until it arrives the page says so, the find bar waits, and a link to a heading in it is kept.

A document is data. Following a link needs a click or a choice from the list, and `src/files/link.rs` allows files of the worktree and addresses of the web only.

A place in a file is a request until the pane is drawn. Only then are the height and the wrapping known, and the part of a long file that holds the line may still have to be read. The background file reader takes the larger limit from the preview and carries the request over to the new contents. A reload compares the old lines with the new ones and moves the first visible line with the text around it.

Preview loading classifies sanitised text with limn-hl once. Drawing resolves token colours from the current palette so changing colours or scrolling does not require another parse. Synchronous loading also runs on the input thread. Highlighting stops at 128 KiB, 8,192 lines, a line over 4,096 bytes or 32,768 coloured tokens. The remaining preview stays plain.

An agent can add, move or delete files while a menu is open. A row number would then belong to another file, so the menu and the dialogs of the tree hold the path that was clicked and check it again on the thread that does the work. A new name is taken with a rename that fails when the name exists, because a check before the rename leaves a gap. Some network file systems cannot do that. There the name is taken with an empty file or folder first, which the rename then replaces. A duplicate is written under a temporary name first, so a half-copied folder never has the final name. The user can stop it, and closing the window stops it too, so that no part of a copy stays in the worktree. What Git ignores is asked from `git check-ignore` on the thread that lists the folders, and unfolding a folder shows its names at once and drops the ignored ones a moment later.

The marks of the tree come from the same scan as Changes and are reduced to one state for each path. While only Files is open, a slower scan keeps them current. It backs off when nothing changes.

Notes and copied places are about lines of the file. The rows on screen name the lines they come from, so a note can be made and is marked in the reading view as in the source.

A table is never held in memory. A thread notes where every 64th record starts, 24 MiB at a time, and reads a few hundred records around the ones on screen. Column widths come from the first of them and stay, because columns that move while scrolling are hard to follow. A quote that is never closed ends after 1 MiB, so one damaged row cannot hide the rest of the file. There is no sorting or filtering. Both need the whole file for every answer, and a session with the right tool does it better.

Pictures of a file tab use the graphics protocol of the terminal, like pictures of a session. A thread decodes the file with the `image` crate, applies the orientation in it and writes the pixels to a temporary file that the terminal reads and deletes. Sending them through the screen's stream would hold up every other pane. The tab draws numbered cells, so zooming only places the same pixels on another grid and moving only changes the numbers. A picture that is no longer on screen is taken back. A picture is data from anyone: a few bytes can claim billions of pixels. The size it claims is checked before memory is taken, one picture is decoded at a time, and decoding ends at the next read of the file once its tab is gone.

The built-in editor reads the complete file independently because previews can be clipped or sanitised. Colours come from a thread that reads the whole text. Until it answers, each line keeps its colours and moves with the text around it, so typing in a long file never waits. Another thread watches the file. A change there is compared with the text the editor last read. Lines changed on one side only are merged, and the others are left to the person. The editor keeps line endings, checks the on-disk contents before replacing the file and preserves permission bits. The last check comes after the new text has reached the disk, which can take long, and right before the rename. The replacement has a new inode. Use an external editor for files with extended attributes or ACLs that must be retained. External editors run directly in the worktree and borrow the terminal until they exit. Returning invalidates pending preview reads.

## Jumping

`src/jump.rs` builds its list from what the window already holds when it opens and asks no disk, service or daemon. Commands come from the table that keys and menus use, so a new command appears there without another line. A command is offered only where its key would work.

Every pass of the event loop compares the worktree and the page in front with the latest of up to 60 places, so no action has to report where it led. The places live as long as the window. They hold pages rather than tab numbers, so a file whose tab was closed opens again. A second list keeps them in the order of the visits for going back and forward. Groups keep a fixed order while nothing is typed. With a query the group of the best match comes first, and use within the window and a waiting session count towards a match.

Names of all files are left to **Open file**, which reads them on a thread. The last row hands the query over.

## Links in a live session

What counts as a link on a screen is decided in the protocol crate, `subline_terminal_proto::links`, which the terminal window uses too. The window leaves Ctrl+click on a path to the workbench, because the path belongs to the session shown inside and only the workbench knows its folder. It does so only while a cell of the status bar carries the link `links::PATHS_TAKEN`, which is drawn while a terminal has the focus. A workbench from before this feature has no such mark, so the window still opens its paths. Addresses are opened by whichever sees the click first, which is the window. It reads the rows of the workbench, not those of the session inside, so an address that reaches the right edge of a pane would open with its end missing or with the border in it. The cells of such an address carry it as a hyperlink (`links::at_edge`), and the window opens that. When the end is not on the screen, they carry `links::PATHS_TAKEN`, and the click opens nothing.

Whether a name is a file has to be asked of the disk, so a thread looks and the event loop goes on. The press and the release are kept until the answer comes. They go to the program in their order when there is no link, when the disk takes longer than 700 ms, or when a key is pressed first. Underlining works the same way with one thread at a time, and a change of the screen removes it. At most four threads wait for a disk that hangs.

`Worktree::beside` chooses the pane. It never covers another terminal and never changes the active pane, so the attachment and the keyboard stay where they were. A place in a file that is not the active tab waits in `Tab::goal` and is applied each time the pane is read again, until the user scrolls it.

## Commands to a running window

An agent that has changed a file needs a way to put it in front of the user. Each window listens on a socket of its own, named after its process, in `$XDG_RUNTIME_DIR/subline-code`, or in `run` under the state directory where there is no runtime directory. The folder is private (0700) and the window compares the user of each peer with its own. A connection carries one question and one answer. Both are JSON behind a length of at most 64 KiB and name the version of the messages, so a window that runs an older build is told apart from a broken one. A window removes the sockets of windows that were killed when it starts. It serves eight commands at a time and the others wait in the socket's queue.

Threads read the messages, scan a repository for `--diff` and look for new worktrees. The event loop only answers from what it holds. An external editor stops that loop, so a question expires after three seconds and the command says that the window does not answer. An expired question is never carried out later.

The command asks every window at once, and gives up on one that is silent for five seconds, such as a stopped process. It asks how near its session is: focused, in a tab, or started from the window, for the session itself and then for its parents. Session numbers count only when both use the same daemon. Without a session the only window is taken, then the only one that knows the path. A tie is an error that lists the windows, because a file in the wrong window looks like a file that was never opened.

A window shows only paths of its projects. Opening takes no focus because the user may be typing. The tab it adds is replaced by the next one until the user has seen it, and a page the user is reading keeps its place. `src/channel.rs` holds the messages, `src/app/incoming.rs` what the window does with them.

## Continuing development

Use [the setup and verification commands](../README.md#development) and [task commands](orchestration.md). Reproduce workbench integration issues in a private session. Open two windows, select the same disposable terminal, then change the worktree in only one window. Check that the other window still receives input and that no keystroke reaches an unintended session.

Keep the workbench and terminal repositories independently buildable with matching protocol sources. When changing a protocol interaction, test both checkouts together before installing the development build.
