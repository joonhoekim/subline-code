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
| Sibling terminal checkout | Protocol crate, daemon, PTYs, terminal rendering and the graphical slc button |

The desktop compositor is optional. A standalone terminal can run `slc`. The graphical integration starts `slc --window` for each local window and remembers its host session by ID. A second set of pane controls made it unclear which layout a click would change. The host hides its own list and splits until the user returns to the terminal.

## Shared data and local views

- Usage windows belong to the CLI account and can span projects. A background reader checks up to eight recent session files, reading at most the last 256 KiB of each for rate limit events. The optional status line command atomically replaces a separate file containing only validated usage figures and reset times. The workbench never needs credentials or a provider connection.

- Each window reads the same list of project roots. Changes use a directory lock and atomic replacement. A Git worktree belongs to the main checkout's project. The most specific matching root owns a live session. A lead running in a common parent folder can therefore coexist with sessions in each child project.
- Each worktree keeps its tabs, layout, focus, sidebar and scroll position in that window's memory. Visible files, Git changes and tasks refresh in the background. Reloads preserve the current selection when its root survives.
- Different repositories can contain the same relative paths, and one file can have staged, unstaged and committed edits. Selections and diff tabs use both the section and the path relative to the selected root. The Git worker runs inside each direct child checkout of a non-Git folder and discards results when membership changes. A failed status query affects only that checkout. Committed patches use the merge base and head object IDs from the same comparison that produced the listing.
- The daemon owns the lifetime and screen of each terminal. All attachments share input, output and PTY size. The first click focuses a terminal. Attach after layout so the PTY gets the current pane dimensions. Pause input if the selected project or session disappears.
- Closing a window can leave a detached workbench session. The association between window and workbench lives in the window process. A new window can start a new view.
- Wheel events used to change the worktree or the selected file, which could also redirect input. Lists keep a separate viewport. The drawing pass supplies its bounds, and keyboard navigation resumes following the selection. A focused terminal uses the daemon's per-client scroll offset. Previews request history by session ID and discard replies for earlier offsets.
- A shell can leave a project without ending its session. An open tab keeps its session in that worktree by ID in this window. Other sessions follow directories and parent links. A confirmed exit closes the matching tabs without transferring input to another session. An unexpected disappearance still pauses input. The workspace resolves each member's owner again on click. Only visible worktrees and open task views request task updates. The worker reads one board at a time.
- A lead can finish before its members. The session feed uses the terminal protocol crate's activity projection before grouping by worktree. It keeps both the direct report and the descendant responsible for the displayed state. This lets the view count each question once and link to its source across worktrees. When a guess depends on recent output, the feed retains the snapshot until the next expiry or daemon update. No timer changes the daemon's reports or task records.
- Shell creation leaves name allocation to the daemon. The workbench resolves the assigned name to its session ID while still attached, following renames and stopping on exit. Tabs and input use that ID. Labels use the session's own report even when a descendant supplies its displayed activity, so a question cannot rename the lead.

## File views and editing

Preview loading classifies sanitised text with limn-hl once. Drawing resolves token colours from the current palette so changing colours or scrolling does not require another parse. Synchronous loading also runs on the input thread. Highlighting stops at 128 KiB, 8,192 lines, a line over 4,096 bytes or 32,768 coloured tokens. The remaining preview stays plain.

The built-in editor reads the complete file independently because previews can be clipped or sanitised. It keeps line endings, checks the on-disk contents before replacing the file and preserves permission bits. The replacement has a new inode. Use an external editor for files with extended attributes or ACLs that must be retained. External editors run directly in the worktree and borrow the terminal until they exit. Returning invalidates pending preview reads.

## Continuing development

Use [the setup and verification commands](../README.md#development) and [task commands](orchestration.md). Reproduce workbench integration issues in a private session. Open two windows, select the same disposable terminal, then change the worktree in only one window. Check that the other window still receives input and that no keystroke reaches an unintended session.

Keep the workbench and terminal repositories independently buildable with matching protocol sources. When changing a protocol interaction, test both checkouts together before installing the development build.
