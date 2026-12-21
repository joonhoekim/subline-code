# Workbench architecture

The main interaction is switching between projects, reading a lead session and giving it input. The same person may keep a second window on a diff or file. The workbench runs in a UTF-8 terminal on Linux and macOS. Mouse and touch support depend on the input reports the host terminal sends.

## Ownership

| Location | Responsibility |
| --- | --- |
| `src/main.rs`, `src/ui.rs`, `src/pointer.rs` | Event loop, workbench layout and input dispatch |
| `src/catalog.rs`, `src/registry.rs`, `src/discovery.rs` | Shared project membership, change detection and Git discovery |
| `src/workspace.rs`, `src/dock.rs`, `src/sync.rs` | Worktree tabs, splits and refresh of visible content |
| `src/sessions.rs`, `src/live.rs`, `src/daemon.rs` | Protocol client, session metadata, snapshots, input and local startup |
| `src/tasks.rs`, `src/launch.rs`, `crates/orchestration/` | Task commands, launch supervision and SQLite state transitions |
| Sibling terminal checkout | Protocol crate, daemon, PTYs, terminal rendering and the graphical slc button |

The desktop compositor is optional. A standalone terminal can run `slc`. The graphical integration starts `slc --window` for each local window and remembers its host session by ID. A second set of pane controls made it unclear which layout a click would change. The host hides its own list and splits until the user returns to the terminal.

## Shared data and local views

- Each window reads the same list of project roots. Changes use a directory lock and atomic replacement. A Git worktree belongs to the main checkout's project. The most specific matching root owns a live session. A lead running in a common parent folder can therefore coexist with sessions in each child project.
- Each worktree keeps its tabs, layout, focus, sidebar and scroll position in that window's memory. Visible files, Git changes and tasks refresh in the background. Reloads preserve the current selection when its root survives.
- The daemon owns the lifetime and screen of each terminal. All attachments share input, output and PTY size. The first click focuses a terminal. Attach after layout so the PTY gets the current pane dimensions. Pause input if the selected project or session disappears.
- Closing a window can leave a detached workbench session. The association between window and workbench lives in the window process. A new window can start a new view.

## Continuing development

Use [the setup and verification commands](../README.md#development) and [task commands](orchestration.md). Reproduce workbench integration issues in a private session. Open two windows, select the same disposable terminal, then change the worktree in only one window. Check that the other window still receives input and that no keystroke reaches an unintended session.

Keep the workbench and terminal repositories independently buildable with matching protocol sources. When changing a protocol interaction, test both checkouts together before installing the development build.
