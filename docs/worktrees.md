# Projects and worktrees

Run `slc --layout review` to save a window's tabs, split positions and sidebars. Run it again with the same name to restore the view in a new terminal. Use a different name for a second window. A restored terminal stays in preview until you choose to attach. See [window layouts](layouts.md) for automatic reuse in a local session.

Each directory argument adds a project. For Git repositories, the workspace lists the main checkout and available linked worktrees together. Passing a linked checkout first selects it. Multiple arguments from one repository produce a single project.

In **Overview**, click **New session**, **Browse files** or **Saved**, or select a session to resume it. For a folder, the **Repositories** list below the sessions opens each child repository's main checkout when there is room to display it.

Open a regular folder to keep its own files and sessions alongside the Git projects directly inside it. For example, opening `~/work/git/subline` shows the parent folder, then the desktop, code and terminal repositories with their worktrees. Fold the parent heading to hide the whole group. Hidden directories, symbolic links and common build and dependency folders are skipped. Use **Find repos** to look deeper.

![The repositories found in a folder, with the ones to add marked](images/import-projects.png)

A live agent appears below its **folder** or branch. Click its name to open the session. The number beside the arrow counts the lead and its linked agents. Click the arrow to show or hide the whole tree, or press `o` with Workspace focused to toggle all teams in the selected worktree. Expanding a team leaves terminal input where it is.

## Finding and arranging worktrees

Press `G` with Workspace focused and type part of a project, branch, name or note. Each word must match. ↑ ↓ choose a row, Enter opens it and Esc shows everything again.

**≡** above the list, or `V`, has everything about how it looks:

- **Order**: your own, by name, by last use, or those that need you first. In your own order, drag a worktree within its project, or a project by its heading. The right-click menu has **Move up** and **Move down**. The main checkout comes first in the orders that sort. The order of projects is shared by all windows, like the list itself.
- **Group by** project or by state: **Needs you**, **New results**, **Working** and **Quiet**.
- **Show** all worktrees, all but merged ones, or only those with sessions. The last line says how many are left out, and a click shows them. The selected worktree and those that need you always stay.
- **Details** adds a second line: the branch of a named worktree, commits to push **↑** and pull **↓**, changed files **±**, whether it is merged, ports and your note.

These choices last as long as the window. **Settings** has the defaults. Rows never move while the pointer is over the list, while you type or shortly after. They take their new places once you look elsewhere.

**Name and note…** in the right-click menu gives a worktree a name to show in place of its branch, and a note. Both stay when its sessions end, and every window shows them. Overview shows them, too, and **Jump** finds the name.

A **•** marks a worktree whose agent finished while you were elsewhere. Opening its terminal clears the mark. **Mark as unread** in the menu sets it by hand until you come back, and **Mark as read** clears it. The heading of a folded project shows the mark and how many worktrees wait for you.

**←** and **→** above the list, or Alt+Left and Alt+Right, go back and forward among the worktrees and tabs you were at.

## Several worktrees at once

Ctrl-click worktrees to select them, or press `K` on the current one. Shift-click selects a range where the terminal passes Shift on. Right-click one of them to remove all or to end their sessions. Esc clears the selection.

**Clean up worktrees…** in **≡** looks through all projects and proposes what can go, with the reason: its pull request or branch is merged, also with a squash, its folder is gone, or nobody used it for 30 days. A pull request is no reason when commits came after its merge. Each row also says what a removal would lose. Finished ones without a loss are selected already. You select the others yourself: long unused ones, those with ignored files that no build makes again, and those whose folder may be on a disk that is not mounted. One with uncommitted work, an unfinished merge or rebase, commits that are nowhere else, running programs or an archive command you have not approved cannot be removed together with others. Press `d` on it for the [usual question](#removing-a-worktree) about that one. Before anything goes, slc asks once and offers to delete the branches whose commits or changes are elsewhere, and each worktree is compared again with what you saw.

An agent working in a child repository stays under its lead in this tree. Opening the agent selects its own worktree. Independent sessions each get a row. The tree follows parent links reported by the terminal daemon. Work inside a single session has no separate rows.

Discovery leaves the shared project list unchanged. A separately added repository appears once under its parent and stays available if you remove the parent. Removing only the repository's registration leaves it visible through the parent. Press `r` to check for changes immediately, including in isolated mode.

Run `slc` to reopen the shared project list. If the list is empty, it adds the current directory unless it is your home directory. The subline-terminal button uses `slc --window` to skip this initial addition. Press `-` to request removal of the current project from all windows. Its files, worktrees and sessions remain intact.

## Adding projects

1. Click **+** beside **WORKSPACE** or press `p`. Click a folder to enter it, or use the arrow keys and Enter. Backspace goes up. **Home** opens your home directory. Press F2 to enter a path or paste one directly.
2. Choose the action for the folder shown above the list.
   - **Add folder** (`a`) opens that folder as a project.
   - **New folder** (`n`) creates a project inside it. Type one folder name and click **Create & add** or press Enter. **Back** or Esc cancels before creation. The new folder starts empty, even inside a Git checkout. It remains a separate project when you reopen the workspace.
   - **Find repos** (`s`) searches the folder and its subfolders. Esc stops the search.
3. In the search results, new repositories start checked. Click a row or press Space to toggle it. Use `a` to clear or select all. Confirm with Enter to add the selection in all windows and focus the first new project here. **Added** marks existing projects.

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

Use the wheel over a sidebar, the tab bar, the overview, a pane or the project picker to scroll that area. The selection and keyboard focus stay where they are, even if the selected item scrolls out of view. Arrow keys bring the selection back into view.

## Adding a worktree

Click a project heading to fold or expand it. Click **+** on that heading to create a worktree for the project, or press `w` for the active project. The button in the tab bar still creates a shell.

![New worktree with a branch name, starting revision, suggested folder and agent](images/add-worktree.png)

1. Enter a new local branch name. Choose **Existing branch** or press F2 to use an existing local branch.
2. Tab through the fields or click one to edit it. **From** accepts a commit, branch or tag. Its default is the project's base branch setting, or HEAD in the active checkout of this project, or the first checkout of another project. Uncommitted changes stay in the source checkout.
3. Leave **Folder** blank to use the suggested directory from the project's settings, a sibling by default. Branch slashes become hyphens in the suggested name. An explicit path can be absolute or relative to the source checkout. Choose a path that does not exist.
4. To start an agent in the worktree, choose one under **Agent** with ← →, and type its first instruction under **Task**. The list has the agents found on PATH.
5. Press Enter to create and select the worktree. In existing branch mode, a blank folder opens an already listed checkout of that branch. Esc cancels before submission. Git errors leave the form editable.

From the repository root, the following commands run without an interactive terminal. Each creation prints the new path. Use `r` in an open workbench to pick up changes made outside it.

```sh
./slc context ../project
./slc worktree add feature/search --repo ../project --base main
./slc worktree add fix/scroll --repo ../project --existing --path ../scroll
./slc worktree add fix/login --repo ../project --agent codex --prompt-file task.md
./slc worktree add fix/tests --repo ../project -- npm test
./slc worktree setup ../project-fix-login
./slc worktree remove ../project-fix-login --dry-run
```

The CLI creates a new checkout and rejects branches already checked out. Check `context` and `git branch --list` after a late Git failure. A branch can survive a failed checkout. The workbench never resets or deletes it.

![A file tab alongside the active worktree's reported sessions](images/agents.png)

## Preparing a worktree

A new worktree has only the files in Git. [Project settings](projects.md) can name ignored files to copy, such as `.env`, and a setup command. The command runs in a session you can open. When it fails, the session stays open and `r` runs it again. An agent started with the worktree waits until the setup succeeded, unless the settings say otherwise. **Run setup** in the worktree's menu starts it at any time.

## Removing a worktree

Press `D` or right-click a linked worktree and choose **Remove worktree…**. The question lists uncommitted and untracked files, running sessions, open tasks and ignored files that differ from the main checkout. The branch stays unless you choose **With branch**. Commits that nothing else has are then listed first. The workbench ends the sessions, runs the project's archive command and lets Git remove the folder. See [what removal checks](projects.md#removing-a-worktree).
