# Workbench architecture

The main interaction is switching between projects, reading a lead session and giving it input. The same person may keep a second window on a diff or file. The workbench runs in a UTF-8 terminal on Linux and macOS. Mouse and touch support depend on the input reports the host terminal sends.

## Ownership

| Location | Responsibility |
| --- | --- |
| `src/main.rs`, `src/ui.rs`, `src/pointer.rs` | Event loop, workbench layout and input dispatch |
| `src/catalog.rs`, `src/registry.rs`, `src/discovery.rs` | Shared project membership, change detection and Git discovery |
| `src/workspace.rs`, `src/dock.rs`, `src/sync.rs` | Worktree tabs, splits and refresh of visible content |
| `src/sessions.rs`, `src/live.rs`, `src/daemon.rs` | Protocol client, session metadata, snapshots, input and local startup |
| `src/usage.rs`, `src/usage/rollout.rs` | Local usage reports, expiry and optional status line input |
| `src/tasks.rs`, `src/launch.rs`, `crates/orchestration/` | Task commands, launch supervision and SQLite state transitions |
| `src/inbox.rs`, `src/inbox/` | Cross-project requests, decisions and worktree review |
| Sibling terminal checkout | Protocol crate, daemon, PTYs, terminal rendering and the graphical slc button |

The desktop compositor is optional. A standalone terminal can run `slc`. The graphical integration starts `slc --window` for each local window and remembers its host session by ID. A second set of pane controls made it unclear which layout a click would change. The host hides its own list and splits until the user returns to the terminal.

## Shared data and local views

- Usage windows belong to the CLI account and can span projects. A background reader checks up to eight recent session files, reading at most the last 256 KiB of each for rate limit events. The optional status line command atomically replaces a separate file containing only validated usage figures and reset times. The workbench never needs credentials or a provider connection.

- Each window reads the same list of project roots. Changes use a directory lock and atomic replacement. A Git worktree belongs to the main checkout's project. The most specific matching root owns a live session. A lead running in a common parent folder can therefore coexist with sessions in each child project.
- Each worktree keeps its tabs, layout, focus, sidebar and scroll position in that window's memory. A [window layout](layouts.md) persists resource references and view settings under a private key with one writer. A missing checkout can return later. Saved terminal tabs remain detached until an explicit attachment checks the program identity before and after the daemon resolves the session name.
- The daemon already exposes the PID of each session program. A local workbench checks the daemon peer, process parent, boot identifier and start time to distinguish respawns from a daemon hot restart. A background scan maps [listening TCP ports](ports.md) to those same process trees. No service discovery request goes to a listening socket.
- Different repositories can contain the same relative paths, and one file can have staged, unstaged and committed edits. Selections and diff tabs use both the section and the path relative to the selected root. The Git worker runs inside each direct child checkout of a non-Git folder and discards results when membership changes. A failed status query affects only that checkout. Committed patches use the merge base and head object IDs from the same comparison that produced the listing.
- The daemon owns the lifetime and screen of each terminal. All attachments share input, output and PTY size. The first click focuses a terminal. Attach after layout so the PTY gets the current pane dimensions. Pause input if the selected project or session disappears.
- Closing a window can leave a detached workbench session. The association between window and workbench lives in the window process. A new window can start a new view.
- Wheel events used to change the worktree or the selected file, which could also redirect input. Lists keep a separate viewport. The drawing pass supplies its bounds, and keyboard navigation resumes following the selection. A focused terminal uses the daemon's per-client scroll offset. Previews request history by session ID and discard replies for earlier offsets.
- A shell can leave a project without ending its session. An open tab keeps its session in that worktree by ID in this window. Other sessions follow directories and parent links. A confirmed exit closes the matching tabs without transferring input to another session. An unexpected disappearance still pauses input. The workspace resolves each member's owner again on click. Only visible worktrees and open task views request task updates. The worker reads one board at a time.
- A lead can finish before its members. The session feed uses the terminal protocol crate's activity projection before grouping by worktree. It keeps both the direct report and the descendant responsible for the displayed state. This lets the view count each question once and link to its source across worktrees. When a guess depends on recent output, the feed retains the snapshot until the next expiry or daemon update. No timer changes the daemon's reports or task records.
- Shell creation leaves name allocation to the daemon. The workbench resolves the assigned name to its session ID while still attached, following renames and stopping on exit. Tabs and input use that ID. Labels use the session's own report even when a descendant supplies its displayed activity, so a question cannot rename the lead.

## Inbox and review

An unanswered question can belong to a collapsed project. A submitted report can outlive its terminal. The inbox therefore reads the current runs for the window's complete set of worktree roots in one SQLite snapshot. The existing task boards still load full histories only where visible. The CLI can also query the entire store. Bound members have no access to the lead inbox.

The inbox covers the workbench without switching tabs or taking terminal input. Each window keeps its own read marks. Selection follows the question or review ID across refreshes. An open item retains the original request while the list changes. Decisions use the store's conditional writes on a background thread. A reply targets the original question and a review decision targets the original run. A stale read cannot undo a successful local write.

The diff view uses the selected worktree and the same Git comparisons as Changes. A shared checkout has no reliable attribution for each hunk, so the heading identifies the scope of the diff. Closing the review closes the view without making a decision.

## Coordination across restarts

Stopping a run revokes access while its command can continue to edit files. The supervisor holds an exclusive file lock while observing the command and writes an exit marker when the command ends or fails to start. The lock closes on exec. A missing lock without a marker means the outcome is unknown. Each registration has its own observation file because terminal numbers, run IDs and PIDs can all be reused.

A browser preview belongs to one report. Plain links use the desktop opener after a fresh check of the pending review. A [live tab](orchestration.md#handing-off-a-live-tab) needs a stable owner because the member can exit before the lead reviews it. A separate process holds the private browser pipe and the original target ID. Its local socket serializes commands, including a pause while the member commits the submission. Each request checks the current registration and run state. The store commits the tab instance and origin with the report in a separate table. An older reader cannot accidentally open a fresh copy of the page.

A member may still be running an older executable when a lead upgrades. An immediate transaction adds dependency and event tables to the version 1 database. Older readers keep their existing queries. A trigger checks dependencies on run insertion even for earlier launchers. Only a new task may add prerequisites, and each prerequisite has a lower task ID. This prevents cycles without a separate graph traversal.

SQLite triggers append identifiers and the transition kind in the same transaction as each task change. A rolled-back update or replayed request leaves no extra event. Each observer keeps its own cursor. Missing terminal output and an observer's absence do not affect the task record.

## File views and editing

Preview loading classifies sanitised text with limn-hl once. Drawing resolves token colours from the current palette so changing colours or scrolling does not require another parse. Synchronous loading also runs on the input thread. Highlighting stops at 128 KiB, 8,192 lines, a line over 4,096 bytes or 32,768 coloured tokens. The remaining preview stays plain.

The built-in editor reads the complete file independently because previews can be clipped or sanitised. It keeps line endings, checks the on-disk contents before replacing the file and preserves permission bits. The replacement has a new inode. Use an external editor for files with extended attributes or ACLs that must be retained. External editors run directly in the worktree and borrow the terminal until they exit. Returning invalidates pending preview reads.

## Continuing development

Use [the setup and verification commands](../README.md#development) and [task commands](orchestration.md). Reproduce workbench integration issues in a private session. Open two windows, select the same disposable terminal, then change the worktree in only one window. Check that the other window still receives input and that no keystroke reaches an unintended session.

Keep the workbench and terminal repositories independently buildable with matching protocol sources. When changing a protocol interaction, test both checkouts together before installing the development build.
