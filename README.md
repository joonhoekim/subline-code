# subline-code

A terminal workbench for projects, Git worktrees and live sessions. Each window has its own view of the shared project list.

![Choosing repositories in the workbench](docs/images/import-projects.png)

## Getting started

Run from the repository root in a UTF-8 terminal on Linux or macOS. True colour works best. Use a recent stable Rust toolchain, Git and a checkout of subline-terminal at `../subline-terminal` relative to the repository root. Cargo uses its protocol crate.

```sh
./slc . ../subline-terminal
```

The source launcher builds and starts the release binary. To use `slc` without Cargo or enable the subline-terminal button, [build the local package](docs/packaging.md) and put its bin directory on PATH.

Files, Git and saved tasks work offline. Shells and member launches use a compatible local subline-terminal daemon. When none answers, creating a shell or starting a member starts `subline-terminald` from the executable's directory or PATH. Browsing the workspace never starts a daemon. Set `SLC_NO_AUTOSTART=1` to manage startup yourself. An explicit `SUBLINE_TERMINAL_SOCKET` also disables startup.

## Workspace

Each directory argument adds a project. For Git repositories, the workspace lists the main checkout and available linked worktrees together. Passing a linked checkout first selects it. Multiple arguments from one repository produce a single project. A regular folder appears as a project with a single entry.

Run `slc` to reopen the shared project list. If the list is empty, it adds the current directory unless it is your home directory. The subline-terminal button uses `slc --window` to skip this initial addition. Press `-` to request removal of the current project from all windows. Its files, worktrees and sessions remain intact.

### Adding projects

1. Click **+** beside **WORKSPACE** or press `p`. Click a folder to enter it, or use the arrow keys and Enter. Backspace goes up. **Home** opens your home directory. Press F2 to enter a path or paste one directly.
2. Choose **Find repos** (`s`) to search the current folder and its subfolders. Esc stops the search. To open a single folder, including one without Git, choose **Add folder** (`a`) instead.
3. New repositories start checked. Click a row or press Space to toggle it. Use `a` to clear or select all. Confirm with Enter to add the selection in all windows and focus the first new project here. **Added** marks existing projects.

Search checks up to eight levels below the selected folder. It skips hidden folders, symbolic links, submodules and common build and dependency folders. It stops inside each repository found below the starting folder. To look inside a repository, start the search there. Linked worktrees appear under one project.

For a read-only preview use `project scan`. The recursive add command imports all matches immediately.

```sh
slc project add ../atlas
slc project scan ~/work
slc project add --recursive ~/work
slc project list
slc project remove ../atlas
slc --isolated .
```

`--isolated` bypasses only the project list. Tasks and daemon sessions still use the same stores.

Select a worktree on the left to restore its tabs, panes, scroll positions, expanded folders and right sidebar. Each window keeps these choices in memory. Two windows can view different worktrees or follow the same session. A change to the project list usually appears in under a second. Visible files and folder listings refresh about every 700 ms and visible Git changes about every three seconds. Press `r` for an immediate refresh.

### Adding a worktree

Click a project heading to fold or expand it. Click **+** on that heading to create a worktree for the project, or press `w` for the active project. The button in the tab bar still creates a shell.

![New worktree with a branch name, starting revision and suggested folder](docs/images/add-worktree.png)

1. Enter a new local branch name. Choose **Existing branch** or press F2 to use an existing local branch.
2. Tab through the fields or click one to edit it. **From** accepts a commit, branch or tag. Its default is HEAD in the active checkout of this project, or the first checkout of another project. Uncommitted changes stay in the source checkout.
3. Leave **Folder** blank to use the suggested sibling directory. Branch slashes become hyphens in the suggested name. An explicit path can be absolute or relative to the source checkout. Choose a path that does not exist.
4. Press Enter to create and select the worktree. In existing branch mode, a blank folder opens an already listed checkout of that branch. Esc cancels before submission. Git errors leave the form editable.

From the repository root, the following commands run without an interactive terminal. Each creation prints the new path. Use `r` in an open workbench to pick up changes made outside it.

```sh
./slc context ../project
./slc worktree add feature/search --repo ../project --base main
./slc worktree add fix/scroll --repo ../project --existing --path ../scroll
```

The CLI creates a new checkout and rejects branches already checked out. Check `context` and `git branch --list` after a late Git failure. A branch can survive a failed checkout. The workbench never resets or deletes it.

![A file tab alongside the active worktree's reported sessions](docs/images/agents.png)

### Files

Select a directory to toggle it or a file to open a read-only tab. Text previews are limited to 512 KiB. The tree skips symbolic links and common build directories. Long lines are clipped.

### Agents

Press `2` to see [tasks and decisions](docs/orchestration.md) for this worktree above its sessions. Select a task to open the history and evidence in a centre tab. Use `slc task --help` for assignments and replies.

The list includes live sessions and the conversation records reported by subline-terminal. The newest conversation for a session in this worktree appears with its live session. Older reports show metadata, including a transcript path when provided. The workbench does not read external transcripts or run resume commands.

Live sessions belong to the most specific worktree matching their reported directory or working directory. Unmatched children inherit their parent's worktree. Past conversations use their own reported directory when available. The hosting session is hidden.

Choose a live session, click its tab or click its pane to type immediately. The click that takes focus stays in the workbench. Switching back to a worktree restores input to its selected terminal. With no open tabs, a worktree with exactly one reported top-level agent can open it directly. Press Ctrl+] or F6 to leave input and keep a preview. Closing a tab or quitting leaves sessions alive.

All windows attached to a session send input to the same PTY and see the same output. Its size can change when another window attaches, resizes or types. If the connection fails or another window removes your project while you type, input pauses until you click or press Esc. After a daemon disconnect, reopen the session from Agents.

Inside the attached pane, applications requesting mouse tracking receive cell-based clicks, releases, motion and wheel events according to their terminal modes. Other panes and the sidebars keep their own controls. Touch works when the outer terminal converts gestures into mouse reports. Pixel mouse mode, pinch and direct multitouch are unsupported.

### Changes

The source control panel lists staged, unstaged and untracked paths with Git's two-column status. Select a path to open its unified diff in the centre. Staged changes appear before unstaged changes. A diff and the file itself can both be open. Patches are read-only and limited to 256 KiB and 8,192 lines each.

![Source control with the selected path's diff](docs/images/overview.png)

## Docking

Open two tabs. Drag a tab to the left, right, top or bottom of a pane and release inside the highlighted outline. Drop in the middle to replace the target or swap two visible tabs. Drag along the tab strip to reorder tabs. Click a pane to focus it. Only the focused pane can attach to a session.

Dragging a divider changes the split ratio. Drag the outside borders of the centre to resize the sidebars. When space runs out, only the focused pane appears. The split returns when the window grows. Press `u` to return to one pane while keeping all tabs open.

![File and task panes inside a Ghostty window](docs/images/docking.png)

## Colours

Press `t` to toggle between the selected palette and the other preset. Use `SLC_THEME=terminal slc` to inherit the terminal background, foreground and ANSI colours. The default preset uses RGB colours. Set overrides in `$XDG_CONFIG_HOME/slc/theme.conf` or `~/.config/slc/theme.conf`.

```ini
preset=default
base=#10141c
side=#171c25
mint=#77e0be
gold=215
```

`SLC_THEME` overrides the preset. Individual colours accept `#RRGGBB`, a palette index from 0 to 255 or `reset`. The keys are `base`, `side`, `rule`, `text`, `muted`, `mint`, `gold`, `blue`, `red` and `selected`. Changes take effect on the next launch. Terminal applications keep their own colours.

## Controls

| Keys | Action |
| --- | --- |
| ↑ ↓ or k j | Navigate the active sidebar |
| ← → or h l | Switch worktrees |
| p / - | Add a project / request removal from the shared list |
| w or + | Add a worktree |
| Tab | Switch sidebar |
| 1 / 2 / 3 or f / a / g | Focus Files / Agents / Changes |
| Enter | Open the selection or attach to the selected terminal preview |
| Ctrl+] or F6 | Detach from input mode. Other supported keys go to the session |
| [ / ] | Previous / next tab |
| v / s | Split the current tab to the right / below with another open tab |
| u | Keep only the focused pane visible |
| t | Toggle the palette |
| x | Close the active tab |
| Esc | Show the worktree overview and retain open tabs |
| PgUp / PgDn | Scroll a file or diff |
| n | Create a shell in the active worktree |
| r | Rediscover worktrees and refresh the current view |
| Space | Toggle full width |
| ? / q | Show shortcuts / quit |

Click the worktree, tab, sidebar entry or footer control to use it. Scroll over the main view to read a file or diff. Below 100 columns only the focused sidebar appears. Below 74 columns input mode hides both sidebars. The workbench pauses input below 44 columns or 10 rows.

## Development

The Rust application lives in `src/`. The terminal-independent task store is in `crates/orchestration/`. Both use the root lockfile. See [architecture and development decisions](docs/architecture.md) and [installation](docs/packaging.md#nixos-development-install).

The daemon owns terminal state, session lifetimes, parent links and status reports. The workbench subscribes to session metadata, requests a screen snapshot about every 800 ms during preview and consumes screen updates while attached.

Run these checks at the repository root. For interactive tests, use a private daemon socket via `SUBLINE_TERMINAL_SOCKET` and disposable sessions.

```sh
cargo fmt --all --check
cargo test --workspace --locked
# Include the private session test when a matching subline-terminald is on PATH.
cargo test --locked --test orchestration -- --include-ignored
cargo clippy --workspace --all-targets --locked -- -D warnings
```
