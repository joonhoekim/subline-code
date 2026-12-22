# Window layouts

Give each window a name to reopen its view later, even in a new terminal.

```sh
slc --layout review
slc --isolated --layout notes ~/notes
SUBLINE_CODE_LAYOUT=review slc
```

`--layout` takes precedence over `SUBLINE_CODE_LAYOUT`. Use 1–64 ASCII letters, digits, dots, underscores or hyphens. Start with a letter or digit. Set the variable for one window at a time. If another window owns that name, the second opens with layout persistence disabled.

Without a name, a local subline-terminal session can reopen its view while its host session and daemon socket stay the same. Session numbers can repeat after a daemon restart, so the automatic key includes the socket's device, inode and change time. A new graphical window has a different host. Without a local host key, unnamed views stay in memory. The arrangement of sessions [from before a reboot](../README.md#after-a-reboot) is kept separately, by worktree.

## What returns

The shared project list determines which worktrees are available. An explicit folder in `slc --layout review FOLDER` takes precedence over the saved selection. With `--isolated`, supply the folders again. The saved worktree remains selected if present. Views for absent worktrees stay in the layout without adding them to the project list.

- Each worktree keeps its file and diff tabs, active tab or overview, split directions, divider positions, scroll offsets, word wrap, side by side view, the reading view and the position inside a wrapped line for each file or diff, pinned tabs and tab names, sidebar panel, List or Tree view in Changes, and folded repositories, sections and folders. The window also remembers its sidebar widths, wide view and collapsed projects.
- Each pane restores its own tabs and selection. If the selected tab is unavailable, the pane shows its first remaining tab. Empty panes collapse. Layouts saved with a shared tab bar keep their visible panes. The other tabs return to the focused pane, or the first pane if the window was on Overview.
- File tabs reopen regular files under the same worktree. Missing files, symlinks and paths that cannot be represented in UTF-8 are skipped. Diffs refresh from Git. Older layouts skip retired task tabs and collapse any empty splits.
- Terminal tabs wait for the first successful daemon refresh. Both the session number and the local program's process identity must match. Changing the tabs before that refresh keeps your edits. A restored terminal starts as a detached preview. Click it or press Enter to attach. A temporary disconnect retains verified identities for the next launch. Reopen a disconnected terminal from Agents to use it in the current window.

Restoring a layout never launches commands or sends input. The file excludes editor contents, drafts, conversation records, terminal output and attachment state.

## Storage

`slc` checks for changes about once a second and on normal quit. Each named layout lives in `layouts/named-NAME/layout.json` under the [state directory](orchestration.md#storage-and-trust). The directory is private (0700) and the file is replaced atomically (0600). If a file is corrupt, unsupported or larger than 4 MiB, the window displays a warning and leaves it untouched. To reset a layout, close that window and move its file aside.
