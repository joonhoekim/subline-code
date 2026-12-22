# subline-code

Subline Code brings projects, Git worktrees and live sessions together in a terminal window. The workbench follows desktop GUI conventions. Click a project on the left, work in centre tabs and use the right sidebar to browse files, inspect changes or return to a conversation. Each window has its own view of the shared project list.

![Choosing repositories in the workbench](docs/images/import-projects.png)

## Getting started

Run from the repository root in a UTF-8 terminal on Linux or macOS. True colour works best. Use a recent stable Rust toolchain, Git and a checkout of subline-terminal at `../subline-terminal` relative to the repository root. Cargo uses its protocol crate.

```sh
./slc . ../subline-terminal
```

The source launcher builds and starts the release binary. To use `slc` without Cargo or enable the subline-terminal button, [build the local package](docs/packaging.md) and put its bin directory on PATH.

Files and Git work offline. Shells and worker launches use a compatible local subline-terminal daemon. When none answers, creating a shell or starting a worker starts `subline-terminald` from the executable's directory or PATH. Browsing the workspace never starts a daemon. Set `SLC_NO_AUTOSTART=1` to manage startup yourself. An explicit `SUBLINE_TERMINAL_SOCKET` also disables startup.

## Workspace

Run `slc --layout review` to save a window's tabs, split positions and sidebars. Run it again with the same name to restore the view in a new terminal. Use a different name for a second window. A restored terminal stays in preview until you choose to attach. See [window layouts](docs/layouts.md) for automatic reuse in a local session.

Each directory argument adds a project. For Git repositories, the workspace lists the main checkout and available linked worktrees together. Passing a linked checkout first selects it. Multiple arguments from one repository produce a single project.

In **Overview**, click **New session**, **Browse files** or **Saved**, or select a session to resume it. For a folder, the **Repositories** list below the sessions opens each child repository's main checkout when there is room to display it.

Open a regular folder to keep its own files and sessions alongside the Git projects directly inside it. For example, opening `~/work/git/subline` shows the parent folder, then the desktop, code and terminal repositories with their worktrees. Fold the parent heading to hide the whole group. Hidden directories, symbolic links and common build and dependency folders are skipped. Use **Find repos** to look deeper.

A live agent appears below its **folder** or branch. Click its name to open the session. The number beside the arrow counts the lead and its linked agents. Click the arrow to show or hide the whole tree, or press `o` with Workspace focused to toggle all teams in the selected worktree. Expanding a team leaves terminal input where it is.

### Finding and arranging worktrees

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

### Several worktrees at once

Ctrl-click worktrees to select them, or press `K` on the current one. Shift-click selects a range where the terminal passes Shift on. Right-click one of them to remove all or to end their sessions. Esc clears the selection.

**Clean up worktrees…** in **≡** looks through all projects and proposes what can go, with the reason: its pull request or branch is merged, also with a squash, its folder is gone, or nobody used it for 30 days. A pull request is no reason when commits came after its merge. Each row also says what a removal would lose. Finished ones without a loss are selected already. You select the others yourself: long unused ones, those with ignored files that no build makes again, and those whose folder may be on a disk that is not mounted. One with uncommitted work, an unfinished merge or rebase, commits that are nowhere else, running programs or an archive command you have not approved cannot be removed together with others. Press `d` on it for the [usual question](#removing-a-worktree) about that one. Before anything goes, slc asks once and offers to delete the branches whose commits or changes are elsewhere, and each worktree is compared again with what you saw.

An agent working in a child repository stays under its lead in this tree. Opening the agent selects its own worktree. Independent sessions each get a row. The tree follows parent links reported by the terminal daemon. Work inside a single session has no separate rows.

Discovery leaves the shared project list unchanged. A separately added repository appears once under its parent and stays available if you remove the parent. Removing only the repository's registration leaves it visible through the parent. Press `r` to check for changes immediately, including in isolated mode.

Run `slc` to reopen the shared project list. If the list is empty, it adds the current directory unless it is your home directory. The subline-terminal button uses `slc --window` to skip this initial addition. Press `-` to request removal of the current project from all windows. Its files, worktrees and sessions remain intact.

### Adding projects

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

### Sessions

Click **+** in the tab bar or press `n` to [open a shell or an agent](#starting-an-agent). The terminal daemon chooses an unused name for a shell, such as `hopper`, falling back to a number. Older random `shell-` names appear as `Shell 12`, for example.

Open **Agents** to switch sessions. A session can label its tab with a status report such as `subline-terminal status busy 'Check tab focus'`. A recognised agent’s terminal title can also supply the label. The pane header keeps the session name alongside the title.

An arrow beside a state points to a nested session. Click the state to open that session in its own checkout.

While a session is working, a moving mark appears in Workspace, Overview, Agents and its terminal tab. Waiting, monitoring, completed and failed sessions keep still.

A leading `~` marks a state inferred from a notification, recent output from a recognised agent, or a detached child command. Only an explicit report shows `done` or `error`. Three seconds of silence can clear an inferred working state. It cannot complete a turn.

### Adding a worktree

Click a project heading to fold or expand it. Click **+** on that heading to create a worktree for the project, or press `w` for the active project. The button in the tab bar still creates a shell.

![New worktree with a branch name, starting revision, suggested folder and agent](docs/images/add-worktree.png)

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

![A file tab alongside the active worktree's reported sessions](docs/images/agents.png)

### Issues and pull requests

The workbench reads GitHub and GitLab through [`gh`](https://cli.github.com) and [`glab`](https://docs.gitlab.com/cli/), which keep the login. It never sees a token. It changes something on the service only when you say so in a dialog or with a command. A GitLab merge request counts as a pull request below.

Run `slc forge status` if nothing appears. It shows the remote in use, the repository, the account and, when something is wrong, the command that fixes it. The repository comes from `gh repo set-default`, then the remote `upstream`, then `origin`. A fork stands for the repository it came from. A repository that was renamed is found under its old name too. Host aliases from the SSH configuration and private servers work once `gh` or `glab` is logged in to them.

A worktree can keep links to the issues and pull requests it is for. They stay in Git's private folder for that worktree, need no network and disappear with the worktree. Quote `#12` in a shell, or leave out the `#`. Write `!12` for a merge request.

```sh
slc worktree link '#12'
slc worktree link https://github.com/OWNER/NAME/issues/12
slc worktree links
slc worktree unlink 12
```

Press `I` to list the project's issues. Choose one with ↑, ↓ and Enter or click it. The buttons show open, closed or all issues, or those assigned to you. Press `/` to search for words, `label:bug`, `author:NAME`, `assignee:NAME` or `is:closed`. An issue shows its description and comments. The same is available as text or JSON.

```sh
slc issue list crash label:bug --state all --json
slc issue show 12
```

A mark beside a worktree in **Workspace** shows the state of its pull request. Click the mark or press `R` for its page.

| Mark | Pull request |
| --- | --- |
| `×` | A check failed |
| `!` | It has a conflict (red), or changes were requested or threads are unresolved (gold) |
| `•` | Checks are running |
| `✓` | All checks passed |
| `○` | Open without checks |
| `◆` `◇` | Merged, closed |

One request covers all branches of a project. It repeats every 30 seconds while checks run and slows down to 15 minutes while nothing changes, also when checks have been waiting for an hour. Several windows share the answers. A project that is not on screen is not asked about. When a request fails, or the service's request limit is used up, the page says so and keeps the last known state with its age. **Settings → Pull request marks** turns the marks off. `slc pr status` prints the state of every worktree of the project.

`slc pr watch` waits until something happens to the pull request of the current worktree and prints it: a failed check, the end of all checks, a comment, a review, a conflict, a merge. An edited comment is not printed again. Use `--until checks`, `review` or `merged` to wait for one kind, `--timeout SECONDS` for a limit and `--json` for one JSON object on each line. The output ends with a cursor. Pass it to `--after` to continue without missing or repeating anything.

```sh
slc pr watch --until checks --timeout 1800
slc pr watch 41 --after CURSOR --json
```

The page shows what the merge still waits for, each check with its steps and times, the review threads with their code, the comments and your links. Press ↑ and ↓ to go from button to button and Enter to press one. A click on a check shows all of its steps. A check of another service names the server that **Browser** leads to. **Log** opens the log of a job at the failure, and **Whole log** adds the rest, up to the last 4 MiB. **Files** shows the changes without a checkout, with the same view, notes and marks as your own changes. A note belongs to the worktree it was written in, so it can be called outdated there when that worktree has other files.

These buttons change something on the service. Each names the repository and the number first, and appears only when the service allows it.

| Button | What it does |
| --- | --- |
| **Create a pull request…** | For a branch without one. The title and the text come from its commits and the repository's template. The branch has to be pushed, which its [branch tab](#branches-and-remotes) does. |
| **Comment…**, **Reply…** | Write with Enter for a new line and send with Ctrl+S. Esc keeps the text for the next time, also after the window closes. |
| **Resolve**, **Open again** | Acts at once, since the other button takes it back |
| **Run again…** | One failed job, or all failed jobs of a run |
| **Merge…** | Shows the methods the repository allows, what is missing and what happens to the branch there. GitLab lets you choose about the branch for each merge. GitHub follows the repository's setting. It is refused if there are newer commits than you saw or if it now goes into another branch. |
| **Merge when ready…** | The service merges it by itself once nothing is missing |
| **Mark ready…**, **Close…**, **Reopen…** | Ask first |

Every change is sent once. If the connection breaks after sending, the workbench asks the service whether it arrived and tells you. It never sends again by itself. The text is there when you open the dialog again, and the dialog says if it was sent without an answer. Only one change of a pull request goes out at a time.

Once a pull request is merged with all commits of a linked worktree, its page offers to remove that worktree. The usual list of what would be lost comes first. When the commits were squashed or rebased, the list says that the main branch has their changes, as far as the last fetch shows.

**All pull requests of the project** at the end of the page, or the menu of the worktree, opens a list with the state of each. **mine** and **to review** narrow it, and **all projects** adds the other projects of the sidebar. Every pull request opens in a tab, where **New worktree** checks it out.

```sh
slc pr view 41 --json
slc pr checks
slc pr log --job test
slc pr diff 41
slc pr list --to-review --everywhere
```

The same changes are commands too. They print what they send and wait for `yes`. Without a terminal they send nothing unless you add `--yes`.

```sh
slc pr create --draft
slc pr comment 41 --body 'Fixed in the last commit'
slc pr rerun 41 --job failed
slc pr merge 41 --method squash --head COMMIT
```

On GitLab a line of a comment or a description that starts with a quick action, such as `/merge`, `/approve` or `/close`, acts when it is sent. The dialog names such lines and asks before it sends them. `slc pr create` and `slc pr comment` refuse them unless you add `--quick-actions`. A line inside a block of code is only text.

To work on an issue or a pull request, open the issue and click **New worktree**, or type `#12` or the address as the branch name in the form for a new worktree. The form returns with a branch name to check. A pull request gets its own commits and branch, also from a fork. When a fork's branch has the name of one of yours, the new one is called `OWNER-BRANCH`. If a branch or worktree for it exists, that one is offered. The project's settings apply as for any new worktree, but the setup command and the ignored files, such as `.env`, are left out when the commits come from a fork. Read them first, then choose **Run setup** in the worktree's menu or run `slc worktree setup`. It names the files and asks before it copies them. The command prints the path.

```sh
slc worktree add --from 12
slc worktree add --from https://github.com/OWNER/NAME/pull/41
```

### Jumping

Press F12 or click **Jump** in the status bar for one list of projects, worktrees, sessions, open tabs, recent files, linked issues and pull requests, and commands. F12 works while a terminal has the keyboard, too, and Esc returns to it.

The list opens with the places you were at in this window, the previous one selected. F12 and Enter go back to it, and once more returns. Sessions that wait for you come next. Type letters of a name in order, or several parts separated by spaces. What you used last comes first among similar matches, and a waiting session before others. The last row looks for a file in the worktree with what you typed.

Issues and pull requests appear once the window has read them for the marks beside a worktree. Issues of another repository and other pages open in the browser.

### Files

Click a directory to expand or fold it, or click a file to preview it. In **Files** and **Workspace**, tree lines show which entries share a parent. Long names keep their beginning and end. Drag the panel divider to reveal more of a name. The tree skips symbolic links and, at first, what Git ignores. Text previews show up to 512 KiB. Click **‹** or **›** to read long lines. Shift+wheel, a horizontal gesture and Ctrl+Left/Right also scroll sideways. Line numbers stay in place. In wider panes, **Col** shows the first visible column when scrolled. Click **Wrap** or press Ctrl+G to wrap at word boundaries. A **↳** marks a continuation. Each file tab remembers its own setting and horizontal position. Recognised file types use syntax highlighting in every pane. Unknown formats and text beyond the highlighting limits remain readable as plain text.

Click **New** above the tree to make a file or a folder in the selected folder. Right-click a row, or press Shift+F10 or the Menu key, for everything that can be done with it:

- **Rename…** (F2) and **Duplicate** never replace an existing file. The dialog names the problem and keeps what you typed. Open tabs and review notes follow a renamed file or folder. While a large copy runs, the panel shows how much is done and **New** becomes **Stop**, which leaves nothing behind.
- **Delete…** (Del) asks first and moves the file or folder to the system trash. The question says when it has changes that are not committed or holds a Git repository. Without a trash program it says so and offers to delete for good.
- **New shell here** starts a shell in that folder.
- **Copy path** and **Copy relative path** copy where it is. The menu of a line in an open file has **Copy path and line** for `src/a.rs:12`. Tables and pictures do not have it.
- **Show hidden files** and **Show ignored files** are in the menu of the free space below the tree and in the list of commands (F12). They change this window. Settings hold the starting choice.

An action applies to the file you clicked, even when an agent changes the tree at that moment. If that file is gone, nothing happens and the status bar says so.

A mark after a name shows its state in Git as in **Changes**, and **•** marks a folder with changes inside. The tree opens the folders of the file in the active tab and selects it. Turn off **Follow open file** in Settings to keep the tree as it is, and choose **Show in Files** from the menu of a tab when you need it.

Click **Open** above the tree or press Ctrl+P with workbench focus to open a file by name. Type letters of its name or path in order, or several parts separated by spaces. A capital letter makes the search match case. Files you had open come first, and the list fills while the worktree is still being read. Click a row or press Enter to open it. Add `:12` or `:12:5` to go to a line and column. You can also paste an absolute path inside the worktree or compiler output such as `src/a.rs:12:5: error`. Files that Git ignores are left out until you click **Ignored files** or press Alt+I. A file named by its whole path opens either way. The list comes from `rg`, or from Git when `rg` is not installed.

A line past the first 512 KiB is read in the background, up to 8 MiB. When a file changes on disk, the text on screen stays in place even if lines were added above it.

Click **Search** above the tree or press `/` with workbench focus to search the contents of the worktree. The search starts when you pause typing. A new query stops the old one. **Aa** (Alt+C) matches case, **Word** (Alt+W) finds whole words and **.\*** (Alt+R) reads the query as a regular expression. **Only in** and **Leave out** take patterns separated by commas, such as `*.{rs,ts}, src/ui`. A pattern without a slash matches at any depth. Tab moves between the fields. Right-click a folder and choose **Search in folder** to fill in **Only in**.

Results appear by file as they are found, up to 5,000 lines. Use the arrow keys and Enter, or click a match, to open the file there. The results stay in their tab. Press F4 or Shift+F4 anywhere outside a terminal, or click **‹** and **›**, to open the next or previous match. Click a file name to fold its matches. The search uses `rg`, or `git grep` when `rg` is not installed, and skips binary files and files that Git ignores. The two differ in some details of regular expressions, so the line above the results names the one in use.

Click **Find** beside the file name or press Ctrl+F to find text in the open file. The bar shows the number of the current match and how many there are, up to 10,000. Press Enter or Shift+Enter, F3 or Shift+F3, or click **‹** and **›** to move between them. **Aa** (Alt+C) matches case. Finding covers the whole file, not only the part shown first. For a file over 8 MiB the bar says that it covered the first 8 MiB. Click the page to use its keys while the matches stay marked, and press Esc to close the bar.

Markdown files open for reading, with headings, lists, tables, quotes, footnotes and coloured code. Click **Read** or press `m` to switch between this view and the source at the same place. Tables fit the width of the pane. Their cells wrap, and in a very narrow pane each row becomes a list of names and values. A file that is being written keeps the place you are reading. HTML is not interpreted beyond a few tags that change letters, such as `<b>`, `<kbd>` and `<br>`. The rest shows as text.

Click a link to follow it, or press Shift+L to choose one from a list. A link to a file opens it in a tab, at the heading or line it names. Links outside the worktree stay closed. A web link opens in the default browser. Images show as **▧** and their description. In a subline-terminal window, a local image inside the worktree also gets a thumbnail where the terminal has room for one. Click the name to follow it like any other link. Nothing is fetched from the web to draw a document.

CSV and TSV files open as a table. The headings stay in place while the rows scroll. Shift+wheel, Ctrl+Left/Right or **‹** and **›** move by a column. Only the rows on screen are read, so a file of hundreds of megabytes opens at once. Home and End go to the first and last row. The number of rows ends with **+** until the whole file has been counted. Press `m` or click **Table** to see the text. Finding text switches to it too. A table has at most 1,000 columns. The text shows the rest.

PNG, JPEG, GIF, WebP and BMP files open as pictures with their format, dimensions and size. Press `+` and `-` or use the buttons to change the size, and `0` or the percentage to fit the pane. The wheel, Shift+wheel and Ctrl+Left/Right move a picture larger than the pane. Pictures need a subline-terminal window on this computer. Elsewhere the tab shows just the facts. A GIF shows its first frame. An SVG file opens as its text. Files over 256 MiB and pictures that need more than 512 MiB of memory are not shown.

Click **Edit** beside the file name or press `e` to edit the file. The built-in editor takes the full window and is meant for quick fixes:

| Keys | Action |
| --- | --- |
| Ctrl+S / Esc | Save / return to the preview |
| Ctrl+Z / Ctrl+Y | Undo / redo |
| Shift+arrows, Ctrl+A | Select |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste what was copied here. Your terminal's own paste works as well |
| Ctrl+F | Find and replace. Tab switches the fields, Enter goes on or replaces, Alt+Enter replaces all, Alt+C matches case |
| F3 / Shift+F3 | Next / previous match |
| Ctrl+G | Wrap long lines |
| Ctrl+D | Compare your text with the file on disk |

If you have unsaved changes, choose Save, Discard or Back when you leave. When the file changes on disk while you edit it, a bar offers four answers. F5 compares both texts, F6 merges what does not overlap, F7 takes the file and F8 keeps your text. Nothing is written before you save, and undo brings your text back after F6 and F7.

The built-in editor handles regular UTF-8 text files up to 512 KiB. Use an external editor for larger files, very long lines, hard links, mixed line endings or special file metadata. To use Neovim, put `nvim` on one line in `$XDG_CONFIG_HOME/slc/editor` (usually `~/.config/slc/editor`). Arguments are allowed. The file path is passed as a separate argument. Close the editor to return to the workbench.

For one launch, `SLC_EDITOR='nvim -u NONE' slc` overrides the file. Use `SLC_EDITOR=builtin` to select the built-in editor.

### Selecting text

Drag over the text of a file or a Markdown document to select it, also past the edge of the pane. Shift and a click extend the selection. With the keyboard, Shift+↓ selects the first line on screen or the line a search opened, and Shift+↑ and Shift+↓ change the selection by a line. In a diff the same keys and the mouse select [lines](#reading-diffs). Esc drops the selection.

`Y` or **Copy** copies the text as the file has it. In a document shown for reading it is the text on screen, without markup.

`H`, **Send…** or **Send to session…** in the context menu sends the selection to a session that you choose, together with its path and lines. The dialog shows the exact text and lists the sessions of this worktree first, then those of the others, which get the whole path. The text is pasted without Enter, so you can add what to do with it. The session opens afterwards. A session that asks a question or takes no paste gets nothing, and the dialog says why.

### Starting an agent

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

#### Model, effort and permissions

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

The defaults are the tables `[agents.NAME]` in `~/.config/slc/defaults.toml` and in the [project's settings](docs/projects.md). A repository's `.slc.toml` can suggest a model and an effort. It cannot set arguments, variables or permissions.

#### From the command line

`slc agent list` prints the installed agents. `slc agent start claude --prompt "Fix the failing test" ~/project` starts one from the command line and prints its session number.

### Checking the setup

`slc doctor` looks at what slc and its agents need: programs and their versions, the hook of each agent, the skills, the session daemon, notifications and push messages, automations, and folders that have to be private. It changes nothing. Each problem comes with the command that puts it right, and with `--json` the result is for a program. The command ends with 1 when there is a problem. A hook that you never set is a note, and does not count as one. One that lacks events, or that calls a program that is gone or from another version, is a problem.

The same list opens with **Setup** in the settings, or `s` there. Where a program can make the change, such as putting in a hook or updating a skill, the page has a button. It first shows the exact change to each file. Only the change you saw is made, so if a file has changed meanwhile, the page shows it again. `r` checks again. Both keys can be changed like any other.

The hook of an agent tells slc what the agent does. Without it, the state is guessed from the screen. `subline-terminal hook claude --install` puts it in from a shell and `--remove` takes it out. Both keep the rest of the file with its comments, and a copy of the file as it was.

### Quick commands

A quick command is a named text, such as a build, a test or a prompt. Press `E`, click **Quick** in the status bar or choose **Quick commands** in a context menu. Type to search and press Enter to run one. **New**, **Edit**, **Delete** and the arrows change the list. Each command belongs to all projects or to one, and goes to one of three places:

- **New tab** runs it in a shell of its own. The tab stays open afterwards with the exit code and a shell.
- **Insert** puts it into the open session without Enter.
- **Insert + Enter** also sends it. If text that you typed or that **Insert** left there is not sent yet, nothing is typed. If the text does not show there, for example at a password prompt, Enter is left to you.

A session that waits for an answer gets nothing.

`{worktree}`, `{branch}` and `{file}` stand for the worktree's folder, its branch and the open file. They are quoted for sh, bash, zsh and fish, so write them outside quotes. In a session with an agent in front, they are inserted as they are. If that agent ends while the list is open, nothing is typed. `${branch}` stays a shell variable.

Your commands are in `~/.config/slc/quick.json`. A repository can offer its own in `.slc.toml` in the main checkout:

```toml
[[quick]]
name = "Test"
text = "cargo test --manifest-path {worktree}/Cargo.toml"
run = "tab" # or "insert" or "send"
```

Before the first run of such a command, slc shows its whole text and asks. It asks again when the text changes.

`slc quick list`, `slc quick run NAME`, `slc quick add NAME TEXT` and `slc quick remove NAME` do the same from a command line. `run` handles only commands that open a new tab, and asks for approval only in a terminal.

### Opening from a command

A command can show something in a window that is already open:

```sh
slc open src/main.rs:12:5
slc open src/main.rs --diff
slc open --worktree ../feature
slc open --artifact ID
```

You keep the keyboard and the tab you are on. The file gets a tab marked **•**, and the status bar shows **↗** with its name. Click that or press `F` to go there, or click **×** to dismiss it. The next command takes the same tab until you have looked at it, so many files in a row leave one tab behind. An artifact or a worktree only appears in the status bar until you go to it. `--focus` goes there at once, unless a dialog is open. Keys you type in the moment after such a change are dropped, so that words meant for a terminal do not become shortcuts.

A command in a session of a window finds that window by itself, also from a shell or a worker started there. If several windows could be meant, `slc windows` lists them and `--window` takes a layout name or number. The path must be in a project of that window. A window with an external editor open does not answer until the editor closes.

### Agents

Click **Agents** or press `2` to open a session or revisit a conversation in the current worktree.

When a lead delegates work, keep talking to the lead in the same conversation. The lead checks the results, explains what changed and asks for your input when a decision requires it. Workers can [delegate independent work](docs/orchestration.md#delegating-from-a-worker) within a shared budget of 20 worker assignments per root run, including the first. Adjust it with `slc task start T1 --max-workers N -- PROGRAM`. A lead sees all its workers with `slc task workers` and can have its session [woken when one needs it](docs/orchestration.md#waking-the-lead). Linked workers appear by name in the expanded Workspace tree. These rows are read-only. The lead handles their messages.

An agent can send you a message with `slc notify 'TEXT'` when nobody is at the window. It goes out through the command set as `push.command` in the settings of subline-terminal. A worker's message [goes to its lead](docs/orchestration.md#messages-to-the-user) unless the lead lets it through.

[A Telegram bot of your own](docs/telegram.md) brings questions to your phone and takes your answers. From there you can also see your sessions, send an agent a line or a picture, follow and stop its work, and start an agent in a project you allowed. `slc telegram send FILE` sends files to the phone. Permission requests can be answered there too once you turn that on. Set it up with `slc telegram setup`.

To give your agents the [subline-code skill](skills/subline-code/SKILL.md), run `slc skill install`. It writes the skill for the agents it finds, or into a folder you name. After an update of slc, `slc skill check` shows which copies are from another version and what differs. `slc skill update` replaces them, except behind a link. A file that you edited is kept beside the new one, as `SKILL.md.before-subline-code`, then `-2` and so on, and the command names it. It covers assignments, questions, review and handoffs. Opening the workbench alone does not start a lead.

Any session can open, read and operate a web page with [`slc browser`](docs/browser.md). The sessions of a worktree share one browser without a window. Run `slc browser show` to look at its page and `slc browser list` to see what runs. Workers use [a browser of their own](docs/orchestration.md#browser-previews) over HTTP or HTTPS within their assignment. Each managed browser uses a fresh profile. Set `SUBLINE_CODE_BROWSER_LOCAL_ONLY=1` to restrict browser commands and preview actions to local pages.

**Agents** shows [listening TCP ports](docs/ports.md) for each local session and its child processes. Run `slc ports` for the full list or `slc ports --json '#42'` for one session. Verify the service and protocol before opening a URL.

The list includes live sessions and the conversation records reported by subline-terminal. The newest conversation for a session in this worktree appears with its live session. Older reports show metadata, including the folder and a transcript path when provided.

Open a past conversation and click **Resume** or press `O` to continue it with the agent's own command in its folder. It opens as a new tab. The context menu of the list has the same command. Both say **NEVER ASKS PERMISSION** when your defaults, or the agent's command for this, let it continue without asking. If the conversation is running in a session, slc goes there, also when another window has just resumed it. slc cannot see an agent in a terminal outside subline-terminal or on another machine, so end it there first. slc never runs a reported command line: it reads which agent and which conversation it names, and uses the command of that agent in `slc agent list`. If the folder is gone or the agent is not installed, slc says so.

#### Context and usage limits

The line above an open session of Claude Code or Codex shows how full its context is. The figure comes from the record that the agent writes, so it needs the agent's hook, and nothing is estimated. Codex also records how much fits. Claude Code tells that only to its status line, so without `slc usage claude` there (see [CLI usage](#cli-usage)) the line shows tokens and no percentage.

When the last turn ended at a usage limit, the same line shows when the limit resets, with a button to continue then. This is off unless you turn it on, and it counts for that one session. You can also turn it on before a limit is reached, with **Continue after a usage limit** in the menu of the tab, or `slc continue on SESSION`, which also works for the session of a worker. `slc continue` lists the sessions it is on for.

A helper in the background then waits for the reset and types this once: `The usage limit has reset. Continue where you stopped.` It does so only while the limit is still the last thing in the record, the agent is in front, and no question or unsent text of yours is there. It waits one minute after the reset, and five for Claude Code, which can continue by itself. When the line could not go in within 30 minutes after the reset, it gives up. The line above the session says so either way, and a click there turns it off.

#### After a reboot

A reboot ends every session. While slc runs, it notes which sessions are open in its worktrees: their names, folders, agents with their conversations, and the places of their tabs. When their daemon is gone, the Overview shows for example **3 sessions from before**. Click it or press `B` to choose which ones to open again. Each row says what it will run:

- An agent whose conversation is known continues it.
- Another agent starts with a new conversation.
- Everything else opens a shell in the same folder. slc does not repeat commands.

Nothing starts until you press Enter or click **Open**. Space or a click selects a row. A row whose folder or agent is gone, or whose conversation is open already, says so and cannot be selected. In a worktree without open tabs the sessions return to their tabs and splits. **Forget** removes the list after a question.

Sessions that you closed are not offered. slc has to be running to see that, so a session closed while no slc was open can still be listed. The page shows about when each one was last seen. Sessions on another machine and folders whose names are not UTF-8 are not noted.

**Keep last screens** in Settings also saves the last 200 rows of each session, so that **Screen** can show them. It is off by default because a screen can hold secrets. The rows stay in a private file on this computer. They are deleted when you open or forget the session, or when you turn the setting off.

#### Reading a conversation

For Claude Code, Codex, Gemini CLI and OpenCode, a past conversation opens as its turns: your messages, the answers, tool calls with their results, thinking, edits as diffs, errors, and after each turn the model and its tokens where the record has them. To read the conversation of a live session, open its tab and press `m`, or choose **Read conversation** in the context menu of the list. Other agents show only metadata.

- Answers look like Markdown files do. The web addresses of their links follow below the text.
- Tool calls and thinking are folded. Click one to unfold it, or press `z` for all of them.
- `{` and `}` go to your previous and next message.
- **Copy** beside a message, a block of code or an unfolded result copies just that, as it was written. `y` or **Copy** above the page copies your message and the answers of the turn on screen. Right-click a row for the same and for the input or the patch of a tool call. Very long results are cut at 64 KB.
- Under each turn that edited files, a row such as **3 files changed +12 −4** names them. Click it for the list. **Diff**, or a click on a file, opens the edits of the turn as a [diff](#changes) with all of its controls. It shows what the agent wrote then, with several edits of one file below one another, and not what became of the file since. Changes made by commands are not in it.
- **Find** or `Ctrl+F` searches the whole record. Enter or **↑** looks upwards, and the down arrow or **↓** looks downwards. Esc stops a search and closes the line.
- At the end the view follows new messages. After scrolling up it stays where it is, and **↓ Latest** goes to the end.

slc reads the file of Claude Code or Codex from its end and loads earlier parts as you scroll, so large records open quickly. Gemini CLI and OpenCode change what they wrote before, so their conversations are read whole, up to 64 MB, and OpenCode's from its database without writing to it. slc keeps no copy and sends nothing. Records of a kind it does not know are skipped and counted in the last row.

#### Searching past conversations

Click **Search** in **Agents**, or press F12 and type `past`, to look through all conversations that Claude Code, Codex, Gemini CLI and OpenCode had on this machine. Without words the page lists the latest conversations.

- A match has all of the words, in any order. A word also finds longer ones that start with it, and Korean, Chinese and Japanese are found by any part of a word. Put a phrase in double quotes.
- The buttons narrow the list to this project, one agent or a time. Alt+P, Alt+A and Alt+T do the same.
- Press ↓ to go to the list and Enter to open the conversation at the match. Ctrl+F goes on from there.

Your messages and the agents' answers are searched, not the output of tools and not what agents said to their helpers. The first search builds an index in the state directory. The newest conversations are there within a second, and the page says how far it is. The index keeps the words of up to 512 MB of text and leaves out the oldest conversations beyond that. It grows only while a page or a command uses it, and a page that is open again after a start waits for a click or a key. **Search conversations** in Settings turns searching off and deletes the index, and `slc conversations clear` deletes it until the next search. See [what the workbench may read](docs/boundaries.md).

`slc conversations search` does the same for scripts and agents. It covers the project it runs in unless you add `--all-projects` or name another one, and `slc conversations read` prints the messages at a match:

```sh
slc conversations search --since 30d 'file lock'
slc conversations search --all-projects --agent codex 'file lock'
slc conversations read ~/.claude/projects/…/ID.jsonl --at 48213
```

#### Handing work to another agent

**Hand off** above a conversation, or in the context menu of a session in **Agents**, starts another agent with a brief. slc drafts it from the record: the first request as the goal, the last request and answer as the state, the files that were edited, room for open points and where the record is. Choose the agent with Tab or a click, edit the brief, and press Ctrl+S to start the agent in this worktree. The first agent goes on undisturbed.

The new agent gets the brief as its first prompt, in the arguments of its command, and can read more with `slc conversations read`. The conversation itself is not converted. Agents that take no prompt at the start are not offered.

#### Handing over what is on screen

Some pages have a button that turns what they show into a brief for an agent. It is there only while there is something to hand over and an agent to take it. Every button is also a command in the [jump list](#jumping).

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

#### Drafts of short texts

**Draft** on the commit tab writes a commit message from the staged changes. **Draft** (Alt+D) in the dialog for a new pull request writes its title and description from the commits and the changes against the base branch as it was last fetched. **Draft it…** on the page of a branch without a pull request opens that dialog with a draft on its way.

The first press says which agent gets your code, and the second agrees to that for this project and its worktrees. If another program answers to that name later, slc asks again. The agent runs without a window, has three minutes and can only read. It starts in an empty folder, so instructions, hooks and servers of the repository do not reach it.

Files that Git ignores, files with names such as `.env` or `id_ed25519` and changes with something like a key in them are left out. **A secret under an ordinary name goes along**, because this is no scanner. The note below the draft names the first five files that were left out, and counts binary files and those too long to be given in full. Press the button again to cancel. The draft goes into the field for you to edit, and **Undo draft** brings your text back. If you typed meanwhile, your text stays until you press **Use draft**. A draft is dropped if the branch, the staged changes or the base branch changed before it arrived. Nothing is committed or published by itself.

Drafts work with Claude Code and Codex, which can be told on the command line to only read.

#### Instructions for agents

**Instructions for agents…** in the jump list has the text and the agent for each of these buttons and drafts, for this project or for every project. slc puts the facts below your text. A repository can suggest texts, see [project settings](docs/projects.md#instructions-for-agents).

#### Tokens and cost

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

### Files named in a terminal

Hold Ctrl and click a file name in a focused terminal, such as `src/main.rs:12:5`, to open the file beside the terminal at that line. The terminal keeps the keyboard. While Ctrl is held over a name that can be opened, it is underlined. Relative names are looked for in the folder of the session and then at the top of its worktree. A name can continue on the next line and can contain spaces.

The file goes to another visible pane, one with a file if there is one. A single pane is split when it is at least 72 columns wide. In a narrower one the file takes the place of the terminal, and the terminal's tab brings it back. A file of another worktree in the window opens there. A file outside the window's projects is not opened, and the window says so.

A web address opens in the default browser, whole when it is wrapped over several rows. One whose end is below the visible rows does not open until you scroll to it. A Ctrl+click on anything else goes to the program. In a session that runs `ssh` or `mosh`, only full paths are looked for. In a Subline Terminal window, the full path of a picture opens outside the workbench, which shows no pictures.

### Preparing a worktree

A new worktree has only the files in Git. [Project settings](docs/projects.md) can name ignored files to copy, such as `.env`, and a setup command. The command runs in a session you can open. When it fails, the session stays open and `r` runs it again. An agent started with the worktree waits until the setup succeeded, unless the settings say otherwise. **Run setup** in the worktree's menu starts it at any time.

### Removing a worktree

Press `D` or right-click a linked worktree and choose **Remove worktree…**. The question lists uncommitted and untracked files, running sessions, open tasks and ignored files that differ from the main checkout. The branch stays unless you choose **With branch**. Commits that nothing else has are then listed first. The workbench ends the sessions, runs the project's archive command and lets Git remove the folder. See [what removal checks](docs/projects.md#removing-a-worktree).

### Resources

Press `M`, click **Resources** in the status bar or right-click empty space in Agents to see what each session uses together with every program it started, the session daemon and this window. Memory on Linux is the proportional set size (PSS), which divides shared pages among the processes that use them. On macOS it is the footprint that Activity Monitor shows. 100% processor time is one processor. Click **CPU** or **Memory** to sort. Click a selected row, or press Enter, to list its programs. Sessions of workers share one row. The page measures every two seconds while it is visible.

**End…**, `K` or Delete ends the selected program or session after a question that names it. A program is asked to end first. If it is still there after four seconds, ending it again offers to use force. The daemon, this window, what it runs in and the sessions of workers cannot be ended there.

**Measure disk** or `d` adds up the worktrees of all projects in the background, and the folders in them that a build or a package manager fills again, such as `target` and `node_modules`. Nothing is measured before you ask. Select a worktree and choose **Remove…** to [remove it](#removing-a-worktree).

```bash
slc resources               # sessions and the daemon
slc resources --json        # every process, in bytes and percent
slc resources --disk        # worktrees of this project and their build folders
```

When memory or a disk with a worktree gets short, the status bar shows a mark such as **! Memory 1.2 GB**. Click it to open the page. **Dismiss** there hides the mark until half of the remaining space is gone, or until there was enough again in between. Each disk has its own line and its own **Dismiss**. The alert never ends anything. **Settings → Low memory** and **Low disk** set the limits or turn it off. On a small disk the limit is a tenth of its size.

### Logs

`slc logs` prints the path of the workbench's log and its last lines. `-n 100` shows more. The log keeps failures such as a layout that cannot be saved, and the place of a crash. It is a private file `slc.log` in the state directory. Past 1 MB it moves to `slc.log.old`, which replaces the one before. Contents of terminals and files, typed text and prompts are not written there. The session daemon and the terminal window have their own, shown by `subline-terminal logs`.

### CLI usage

The status bar shows the higher percentage used for each CLI, marked **CX** for Codex and **CL** for Claude. The period is five hours (`5h`) or seven days (`7d`). In narrow windows the summary shrinks to fit, down to a single **Usage** button.

Click or tap the summary to see both periods, their reset dates and times in your local time zone and, when space permits, the time remaining. Close the details with **×**, a click outside or Esc. With workbench focus, press `U` to toggle details. **Settings → Usage limits** hides the summary. Run `SLC_USAGE=0 slc` to disable usage reads and the display.

The workbench checks local reports every 30 seconds. A percentage can lag behind the service until the CLI reports again. Each figure disappears after its reset time. Values are shared across projects and reflect the last local report, including after a change of account. The workbench never signs in or makes a usage request.

- Codex usage comes from rate limit events near the end of recent session files under `$CODEX_HOME/sessions` (default `~/.codex/sessions`).
- Claude Code can share its [status line input](https://code.claude.com/docs/en/statusline) with `slc usage claude`. This optional command reads JSON from stdin, stores only percentages, reset times and how many tokens fit in the context of each conversation in the workbench state directory and prints nothing. In an existing Bash status line script, add the following before the script reads stdin. Keep the rest of the script in place.

  ```bash
  exec < <(tee >(slc usage claude))
  ```

### Automations

`slc auto` keeps agents and programs that start at set times, such as a nightly update in a worktree of its own. `slc auto service install` turns the schedule on once, with a timer of yours in systemd or launchd. Press `J` in the workbench to see what runs next, how the last run went and what it printed. See [automations](docs/automations.md).

### Changes

Open **Changes** and choose **List** for relative paths or **Tree** for folders. Click a section heading or a folder to fold or expand it. Each section remembers its own folders. Click a file to open its diff. Switching views preserves the selected file and open diffs. Deleted files appear under their original folders.

Press Ctrl+F in **Changes** or click **⌕** (**Filter files…** in the menu of a heading in a narrow panel) to show only the files whose path has the words you type. The former name of a renamed file counts too. Stage, unstage and discard on a heading or folder then apply to the files shown. Esc shows all files again.

With **Changes** focused, press `o` to switch views. Use ↑ and ↓ to move between visible files and folded headings. Backspace folds the enclosing folder, section or repository. Enter expands a folded heading or opens a diff.

Select a non-Git folder in **Workspace** to group changes by checkout. The panel includes the same immediate child repositories as the workspace and skips linked worktrees outside the folder. Each repository heading shows the number of entries, **Clean** or **Unavailable**. Click the name to fold or expand its contents. The repository and section stay visible as you scroll.

Paths under a heading are relative to that checkout. Diff tabs include the checkout name so that two repositories can have the same file open at once. Selecting a single Git worktree shows just its sections.

Each checkout shows only non-empty sections. A file can occur in several sections, each with its own read-only diff tab.

| Section | Comparison |
| --- | --- |
| Conflicts | Unmerged paths |
| Changes | Index to working tree, including untracked files |
| Staged | HEAD to index |
| Committed | Merge base of the comparison branch and HEAD to HEAD |

The Committed heading names the comparison branch. The workbench checks local refs for `origin/HEAD`, `origin/main`, `origin/master`, `main` and `master` in order. It tries the upstream when no default exists or the selected default is the current local branch. It skips Committed when no comparison is available. A branch started from another one in the workbench is compared with that one, and **Compare with…** on the [branch tab](#branches-and-remotes) chooses any other. The choice is kept for the branch in the repository's configuration as `branch.NAME.slcBase`. Refreshing does not fetch from a remote. A renamed file is one entry with its former name behind an arrow. Staging, unstaging and discarding it covers both names. The working tree shows a rename as a deletion and a new file until it is staged.

Each file shows its added and removed lines, and each heading their sum. Binary files have no numbers. In a narrow panel the numbers go before the name does.

![Source control with the selected path's diff](docs/images/overview.png)

### Reading diffs

A diff shows the old and new line numbers, the changed words within a line and the colours of the file's language. It names renames, changed modes, binary files, submodules and a missing newline at the end. Conflicts show the marks of both sides. Up to 16 MiB or 200,000 lines are read at a time. A line at the end says when there is more.

Click **Review** in **Changes** or press `A` to read all files of a section, of the branch or of a recent commit in one tab. **Review all** in the menu of a section heading and **All** above the diff of one file do the same. In this tab:

- Click the name of a file or press `z` to fold it. `{` and `}` go to the previous and next file, `<` and `>` to the previous and next change. **Files** or `y` lists the files to jump to.
- **Viewed** or `m` marks a file as read and folds it. When its changes differ later, it opens again and says **Changed**.
- A refresh keeps the text you are reading in place while files change around it.

- Click **↑ 20**, **↓ 20** or **All** between two parts of a file to show the unchanged lines there, or press Enter on that row. `Z` shows the whole file and folds it back.
- **Diff view…** in the `⋯` menu, or **Jump** (F12), has **Hide white space changes**. The diff then says how many lines that concerns, and **Space hidden** above it shows them again. Staging, notes, line counts and **Viewed** always go by the real changes.

**Split** or `d` puts old and new text side by side in a pane of at least 90 columns. **Wrap** wraps long lines. **Settings** has the defaults for new tabs. `⋯` above a diff has all actions, also in a small window. The ways to show it are under **Diff view…**.

Click a line or press Enter to move through a diff with ↑ and ↓. Side by side, ← and → choose the text. Drag, Shift-click or Shift+↑↓ selects lines. Esc drops the selection and then returns the keys to the workbench.

### History

Choose **All commits…** at the end of the list under **Review** (`A`), or **History** under **Jump** (F12), for the commits of all branches and tags as a graph. **All branches** or `o` changes between them and what is checked out. The list reads further as you move down it, so it opens at once in a repository with hundreds of thousands of commits. It follows branches that move while it is open.

- Enter shows the changes of the selected commit in one tab. **Message** above them leads back to it.
- Space shows the whole message, `y` copies the ID and `w` starts a new worktree at this commit. The context menu has the same actions.
- `/` searches. Words match the message, and `"quoted words"` match as they are. `author:NAME` and `path:NAME` narrow it, also together, and a commit ID starts the list there. Esc clears the search. A search reads the whole history, so it takes seconds in a very large one. Its results appear as they are found.

**File history** in the context menu of a file lists the commits of that file, also under its former names. Rewriting history is left to Git.

### Blame

**Blame** above a file, or **Blame this line** in the ⋯ menu of a diff, shows the commit, author and age of each line. A removed line in a diff opens the version it was removed from. The commit of the selected line is shown below.

- Enter opens the changes of that commit at this file and `y` copies its ID.
- `p` shows the file as it was before that commit, to go further back.

Lines that are not committed yet say **new**. Commits listed in `.git-blame-ignore-revs` at the root of the repository are skipped, and the page says so. Files of up to 8 MiB and 100,000 lines are shown.

### Review notes

Click **+ Note** on a line, or select lines and press `C`, to write a note about them. In a file tab, select lines and press `C` or click **Note**. This works in the reading view of a Markdown file as well. Without a selection the form asks for the lines. A **●** beside a line marks its notes. Click it to edit them. Enter saves the note, Shift+Enter or Alt+Enter starts a new line. The note appears below its code in every diff that has it, and Changes counts the notes of each file.

A note keeps a copy of its code and follows it when lines move. When the code is gone the note is marked as outdated and stays in the list. Notes are private files on this machine, one set for each worktree, and never part of the repository.

Press `N` or click **Notes** for the list. Choose notes with Space, then send, copy, resolve or delete them. All unsent notes are chosen at first. **Send** shows the exact text and the live sessions of the worktree with the likely one first. The text arrives as one paste, and Enter follows if you leave that on. Nothing is sent to a session that waits for an answer, and Enter is refused in a plain shell or while text typed or pasted there is not submitted.

An agent can read the notes itself:

```bash
slc notes list --json        # open notes; --all adds the resolved ones
slc notes send --print       # the exact text; without --print it is sent
slc notes send 3 5 --to lead --no-enter
slc notes resolve 3
slc notes clear --resolved   # or --sent, --all or IDs
```

### Staging and discarding

Click **+** at the end of a row to stage a file, a folder or a whole section, and **−** to take it out again. The bar at the bottom of the panel does the same for the selected row. Ctrl-click or Alt-click files to select several, or Shift-click for a range. With the keyboard, `V` selects a file, Shift+↑ and Shift+↓ extend the selection and Esc clears it. `S` stages the selection, or unstages it when it is staged. The context menu has the same actions.

**Discard** or `X` returns files under **Changes** to their staged version and removes new files. A dialog names the files first. Their current contents go to the system trash through `gio`, `trash-put` or `trash`. Without one of these programs the dialog says that the contents are lost for good, and a file that changes while the dialog is open stays.

- Staging a conflicted file marks it as resolved. The workbench asks first if lines such as `<<<<<<<` remain.
- Unstaging during a merge asks first, because the merge commit would lack those changes.
- A submodule is staged at its current commit. Commit or discard changes inside it from its own checkout.
- When another Git command holds the index, the panel says so and offers **Retry**. The workbench never removes `index.lock`.

### Committing

Click **Commit** at the bottom of **Changes** or press `c` to open the commit tab. It has a message for each worktree and lists the staged files. In a folder with several repositories, select a row of the one to commit first. Enter starts a new line and Ctrl+S commits. The counter shows the length of the first line, in gold above 50 characters and in red above 72. Drafts are kept across restarts. Esc returns the keys to the workbench, and Enter or a click goes back to the message.

If an agent has staged something since the list was drawn, the tab names the difference and commits nothing until you ask again. As with `git commit` in a shell, files staged while a hook runs become part of the commit. The tab names them afterwards, so that you can amend.

- Hooks run in the background with their output in the tab. **Cancel commit** or Alt+X ends the hook and everything it started. After a failure the whole output stays, up to about 5,500 lines. Scroll it with the wheel or PgUp and PgDn, or copy it with Alt+O.
- **Amend** or Alt+A loads the message of the last commit and sets your draft aside. The workbench asks first if a remote branch already has that commit.
- Hooks and signing programs get no terminal, so they cannot ask for a passphrase in the workbench. A graphical prompt still works. Otherwise unlock the key in a shell first, for example with `ssh-add`.
- During a merge, cherry-pick or squash the message starts with the one Git prepared.
- Lines that begin with `#` are part of the message.

### Branches and remotes

The first line of **Changes** shows the branch with the commits to push (↑) and to pull (↓), as of the last fetch. Click it, or press `b` in **Changes**, to open the branch tab. In a folder with several repositories, select a row of the one you mean and press `b`. The tab lists the commits that a push or pull would move and names the remote and branch. Its buttons and keys:

| Action | What it does |
| --- | --- |
| Publish / Push (`p`) | Sends the listed commits. The first push makes the branch follow its new remote branch. With several remotes, or an upstream of another name, a list asks where to. `push.default`, `remote.pushDefault` and `branch.NAME.pushRemote` count as they do for `git push`. |
| Pull (`u`) | Fetches and goes forward. When both sides have commits, it shows them and asks for **Rebase** or **Merge**. |
| Sync (`y`) | Fetches, then pulls or pushes, whichever is due. It asks when both are. |
| Force push… (`!`) | Replaces the remote branch. The question lists the commits it loses. The base branch needs a confirmation of its own first, and so do commits that never were on this branch here or that another person wrote. |
| Rebase on… (`o`) | Fetches, shows the commits of both sides and rebases on the base branch, or merges it. |
| Switch… (`b`) | Switches to a branch, follows one of a remote or creates one from the typed name (Ctrl+N). A branch that is open in another worktree leads there. |
| Compare with… (`=`) | Chooses the base branch for this branch. |
| Fetch (`f`) | Asks the remotes for news. Nothing else changes. |

- Only these actions push, and no agent, refresh or file can start one. A push sends the commits on screen. When the branch, the remote branch or the files behind a question changed meanwhile, nothing happens and the tab says so.
- A force push is refused by the server if the remote branch is not at the commit you were shown.
- A switch away from commits that no branch has lists them first.
- Nothing is stashed. A rebase needs a clean worktree. A merge or switch takes changed files along and stops when it would overwrite one.
- A question names the sessions that work in the same files.
- Commands run in the background with their output in the tab. Cancel with Alt+X. They get no terminal, so a passphrase or an unknown host key ends them with a hint at what to do in a shell.

While a merge, rebase, cherry-pick or revert waits, the tab shows its step and the files in conflict. **Take** uses one side of the selected file, named by its branch. In a rebase the first side is the new base and the second your own commit. **Open** shows the file, and **Mark resolved** asks first when conflict markers remain. Then **Continue** (`g`), **Skip…** (`s`) or **Abort…** (`x`). Skip and Abort list what is lost. On this tab these keys, `1`, `2` and `v` do nothing else, even when nothing waits. Close the tab with Ctrl+W or its **×**. For a submodule, **Take** records the commit of that side and leaves the submodule's files alone. Run `git submodule update` for those.

Fetching by itself is off. **Fetch by itself** in [Settings](#settings) sets the minutes between fetches. It covers the repositories shown in **Changes** or on a branch tab, never asks for a password and shows a failure on the tab only. The worktrees and windows of a repository share one fetch, and it ends when you start a task of your own.

### Questions for you

An agent can put a decision to you with [`slc ask`](docs/orchestration.md#questions-to-the-user). The status bar then shows **1 for you**, the worktree gets a count such as **?1**, and its overview lists the question. Nothing opens by itself. Click one of them or press `W` to see the card.

Choose an option by click or number and then **Send**. **Write** takes an answer in your own words, and **Decline** a reason why not. **Next** goes to another question. A question longer than the card has to be scrolled to its end before anything is sent. The answer goes back to the session that asked.

Permission requests of agents in sessions you opened show on the same kind of card, with the tool, the folder it runs in and the whole command or edit. Choose **Allow this once** or one of the agent's own lasting choices, or press `x` to deny with a reason. Enter alone allows nothing: an option has to be chosen first. This needs `hold_permissions = true` under `[agents]` in the settings of subline-terminal and its hook in the agent. Otherwise the agent asks in its own terminal as usual. A worker's request goes to its lead.

## Tabs and context menus

Right-click a tab, a project, a worktree, or a row in **Files**, **Agents** or **Changes** for actions on that item. For example, right-click a file to open, edit or copy its path. Right-click a worktree to start a shell there. Use the arrow keys and Enter to choose an action, or click outside the menu or press Esc to dismiss it. **Copy path** uses `pbcopy` on macOS, `wl-copy` on Wayland and `xclip` on X11.

Click one tab and Shift-click another to select the range. Ctrl-click or Alt-click toggles individual tabs. Check marks show which tabs are selected and the footer counts them, including tabs scrolled out of view. Some terminals reserve Shift for text selection. In that case right-click the last tab and choose **Select range to here**, or press Shift+Left or Shift+Right with workbench focus.

Right-click a selected tab to close the group, close the other tabs or close everything to its right. Right-click an unselected tab to act on it separately. The **×** on the active tab, Ctrl+W and `x` close the selection. Closing tabs leaves terminal sessions running. Esc clears the selection first.

`X` or **Reopen closed tab** brings back the tab you closed last in this worktree, at the same place, then the one before. A terminal comes back while its session runs. **Pin tab** marks a tab with **◆**: closing other tabs leaves it, and it has to be unpinned before it closes. **Name tab…** gives a tab a name of its own, for example to tell two shells apart. Pins and names are part of a [saved layout](docs/layouts.md).

Press F6 to return to the workbench before using its keyboard shortcuts. In terminal input mode Ctrl+W goes to the running program. Ctrl+Shift+W belongs to the host terminal and may close a pane or window.

## Pictures in a terminal

In a connected SLT session, run `subline-terminal web --title "Report" report.html` or `subline-terminal web http://localhost:3000`. Click **Open web** for a self-contained HTML snapshot or a live page. Use `subline-terminal web --inline report.html` to show local HTML immediately at half the pane height. Drag either horizontal grip to resize it. Scroll over a side margin to move the terminal. **−** folds the page into one line. Click **▸ Web** to resume. Set `web.auto_open = false` in SLT to start folded. Live URLs always require a click. SLT uses WebKit on macOS, WebView2 on Windows and Chromium or Chrome on Linux. The desktop can open the page if the viewer is unavailable. Reattaching leaves the page closed. Disconnected previews show plain text.

Inside SLT, connect to a session and try `subline-terminal image preview.png` with a PNG. The session can also use Kitty, iTerm2 inline files or Sixel. Disconnected previews and sessions with colour disabled in SLC show a marker instead. When a dock pane narrows, a standalone image at the left edge scales to fit. Mixed content and programs that track the mouse keep their grid coordinates. Click an image to inspect the pixels sent by the program. For the original resolution of a scaled preview, open the file with `subline-terminal image`.

On a local SLT host, an absolute image path or an OSC 8 file link can show a thumbnail in the empty space beside it or below it. Click the thumbnail to see the original. Clicking the link still works as usual. A label without a destination stays a label. Set `pictures.link_previews = false` in SLT to turn automatic thumbnails off.

New local shells started by the updated SLT daemon advertise Kitty graphics with `TERM_PROGRAM=subline-terminal+kitty`. If a program in an older shell says image previews are unavailable, start it with `env TERM_PROGRAM=subline-terminal+kitty` before its command. The workbench accepts both terminal names.

When a chat client captures the output of `subline-terminal image preview.png`, look for a thumbnail at the top right of the SLT pane. Click it to inspect the original. Keep the local session connected and in focus until the command confirms delivery. This sends no input to the session.

With terminal input focused, paste a picture using Cmd+V on macOS or Ctrl+Shift+V elsewhere. Check the thumbnail and the path before pressing Enter. Whether that path attaches an image depends on the receiving program.

## Saved artifacts

Right-click a file in **Files** or its tab and choose **Save snapshot**. This saves the file on disk. A later edit or deletion leaves the saved copy intact. Open **Saved** from the project overview or footer, or press **i** with workbench focus. The list covers the project's worktrees. Type to search titles and notes, then click a row or press Enter. **Back** returns to the list. **Close** leaves the browser. Esc goes back one step.

In the detail view, click **View HTML** to run a saved document or **View image** to see a picture in SLT. Click the picture to switch between fit and actual size. Only open HTML you trust. Ordinary previews can run scripts and load network resources. Use **Copy ref** (**c**) to put the local ID, content hash and read command on the clipboard for another conversation. A response links to its source with **↑ #ID** (**p**). Use **Refresh** or F5 to update the list. It shows the latest 500 matches. Use the CLI to list all matches or read the full text of a long preview.

### Try a visual question

In a local SLT session with the matching binaries on PATH, run these from a Subline Code checkout. Replace `ID` with the number in the save result.

```sh
slc artifact save examples/review.html --title "Field notes" --note "Choose a cover"
slc artifact ask ID --inline
```

The form opens inline. If the command output is captured, click **Reply** in the current session. Choose a palette, place the title, mark a point on the illustration and write feedback. Click **Review** to check the answer, **Back** to revise it and **Send** to return one JSON value on stdout. **Cancel** ends the request without a response. Folding the inline form keeps edits while it stays in view. After sending or cancelling, press Esc to return to the terminal. The default is 900 seconds. Use `--timeout SECONDS` to change it.

A successful answer becomes a separate JSON snapshot with a link to the original HTML. If saving fails, the command still returns the answer and writes a warning to stderr. Reopening the source starts the page afresh. See the saved JSON for the actual choices.

The example can replay a choice even after the working file changes. Find the JSON snapshot with `slc artifact list`. Set `reply` to its ID and `original` to its `parent`. These commands combine the two saved versions into another self-contained HTML snapshot. Base64 keeps feedback, including quotes or HTML, out of executable code.

```sh
encoded=$(slc artifact read "$reply" | base64 | tr -d '\r\n')
slc artifact read "$original" |
  sed "s|data-answer=\"\"|data-answer=\"$encoded\"|" |
  slc artifact save - --kind html --parent "$original" --title "Chosen cover"
```

Open **Chosen cover** in **Saved** to see the marked design. Only the example interprets the response fields. Other pages can use a completely different format.

A harness can also call `subline-terminal web --wait design.html` for an unsaved exchange. The page proposes a value with `parent.postMessage({slt: value}, '*')`. If there is no proposed value, the review screen accepts a text response. With captured output the active session shows **Reply**. The process needs access to the shared SLT cache, the local session ID and a built-in viewer. Only use this for an explicit user decision. The reply is data and cannot authorise execution.

### Artifact commands

```sh
slc artifact save FILE [--kind html|png|text|json] [--title TEXT] [--note TEXT] [--parent ID]
slc artifact list [QUERY]
slc artifact show ID
slc artifact read ID
slc artifact open ID
slc artifact ask ID [--inline] [--timeout SECONDS]
slc artifact remove ID --yes
```

Use `-` for stdin. Metadata includes a worktree path, optional Git HEAD and session number, creation time, content hash and optional parent. HEAD records the checkout at save time. The hash identifies the saved bytes even with uncommitted edits. **Read** writes those bytes to a pipe. Use **Open** for PNG files and terminal previews. The HTML-based image viewer needs room for base64 encoding. Use `slc artifact open ID` for images too large for the web viewer.

Explicit snapshots are local to this installation. The `artifacts` directory under the SLC state directory contains a private SQLite index and deduplicated files. Each item can hold up to 8 MiB. The default quota for unique content across projects is 256 MiB. Set `SUBLINE_CODE_ARTIFACT_BYTES` to change it. A full store rejects new content and keeps existing saves. Removing an item clears links from its children. Content shared by other items remains. Removing a project from the sidebar leaves its history on disk. An SLT preview can remain in the separate web cache until expiry.

## External tools

Put an executable or a symlink to it in `$XDG_CONFIG_HOME/slc/tools/` (default `~/.config/slc/tools/`) and restart SLC. Right-click the empty tab strip to open a tool. **b** opens the first tool in filename order. Only install tools you trust.

A tool runs in the selected worktree, without a shell or arguments. It owns its window, server and storage. Standard output and error are discarded. A long-running tool can stop when its standard input reaches EOF. No tool receives a transcript or sends anything to a session automatically.

## Docking

Open two tabs and drag one to a pane edge. Release inside the outline to split the pane. Each pane has its own tab bar. Click **+** in that bar to start a shell there. New files open in the focused pane. Selecting an existing file returns to its tab.

Drag along a tab bar to reorder tabs. Drop on another bar or the centre of a pane to move a tab there. The **×** closes the selected tab in that pane. Range selection, scrolling and the tab menu apply within one pane. Closing its last tab removes the pane.

Click a pane to focus it. Press F7 or Shift+F7 to move between panes and **[** or **]** to switch tabs in the focused pane. Press F6 first when typing in a terminal. Only the focused pane can attach to a session.

Dragging a divider changes the split ratio. Drag the outside borders of the centre to resize the sidebars. When space runs out, the focused pane and a combined tab bar appear. The split returns when the window grows. Press `u` to return to one pane while keeping all tabs open.

## Settings

Click **Settings** at the right end of the status bar, even with no projects open. With workbench focus, press `,` to open it. Press F6 first if typing in a terminal. Click an option to preview it. **Apply** saves defaults for this and future windows. **Cancel**, **×** or Esc restores the previous view. **Defaults** resets the preview. Use Tab or ↑/↓ to move, ←/→ to choose, `r` to reset and Enter to apply.

- **Terminal colours** controls the default text and background in live terminals and previews. **Follow workspace** uses the current workbench palette and is the default. **Original** keeps the host terminal colours. **Custom** shows a separate **Terminal theme** chooser. Click its swatches to preview a palette without changing the rest of the workbench.
- **Shortcut hints** shows shaded key labels beside actions while the workbench has focus. Shortcuts stay active when the hints are hidden. Click **Keys** or press `?` for the list.
- **Tree guides** shows connecting lines in Workspace. Hiding them keeps the same indentation and click targets.
- **Usage limits** shows the available usage reports in the status bar.
- **Motion** animates session activity and operations in progress. Turn it off to keep both marks and text still, including previews.
- **Activity style** defaults to Orbit. Click the sample or press Space on its row to compare all eight styles. Click a style or select it with the arrow keys and Enter. Use the arrows beside the sample to cycle through styles. Click **Apply** to save.
- **Working text** defaults to Highlight. Colour travels across working session names and tab titles. In Overview and Agents it follows the session’s report, or the state label when there is no report. Folder searches, imports and worktree creation use the same effect.
- **Waiting text** defaults to Breathe. A steady **?** and a warm tint distinguish a session waiting for input. Other inactive sessions stay still.
- Click either text sample or press Space to compare Highlight, Aurora, Breathe, Echo, Reveal and Finish on a sentence. Choose **Off** to disable just that text effect. Click **Back** or press Esc to leave the gallery without choosing. In a short window, use **More ↓** or the mouse wheel to see the last settings.
- **Hidden files** and **Ignored files** set what the tree in Files shows at first.
- **Follow open file** selects the file of the active tab in Files.
- **Read Markdown** opens Markdown files for reading rather than as source. Use **Read** or `m` to change one tab.
- **Fetch by itself** asks the remotes for new commits every 5, 15, 30 or 60 minutes while **Changes** or a [branch tab](#branches-and-remotes) shows the repository. It is off by default.
- **Low memory** and **Low disk** set when the status bar marks a [shortage](#resources). The defaults are 5% of the memory and 5 GB.
- **Keep last screens** saves the end of each session to read [after a reboot](#after-a-reboot).
- **Search conversations** allows an index for [searching past conversations](#searching-past-conversations). Turning it off deletes the index.
- **Word wrap** sets the starting view of new file tabs. Use **Wrap** or Ctrl+G to change one tab.

The workbench stores these preferences in `$XDG_CONFIG_HOME/slc/settings.json` or `~/.config/slc/settings.json`. Other open windows keep their settings until restarted.

### Colours

In **Settings**, click the colour swatches beside **Theme** or press Space on that row. The chooser shows each palette on its own background. Click one, or use the arrow keys to preview and Enter to select. **Back** or Esc restores the previous preview. Click **Apply** to save.

**Midnight**, **Ember** and **Orchid** are dark palettes. **Glacier**, **Paper** and **Sage** are light palettes. The same names in lowercase work as presets in `theme.conf` and `SLC_THEME`.

Choose **SLT** for the terminal palette, **Dark** for the original workbench palette or **ANSI** for host colours. **Auto** follows the preset in `$XDG_CONFIG_HOME/slc/theme.conf` or `~/.config/slc/theme.conf`. Press `t` to switch the theme temporarily in this window.

- `slt` reads the configured subline-terminal foreground, background and palette on first use. This is the starting preset. If the command is unavailable, the workbench uses the bundled subline-terminal palette.
- `terminal` uses the host terminal's foreground, background and ANSI colours. Try it with `SLC_THEME=terminal slc`.

Existing configurations with `preset=default` keep the original workbench RGB palette and can still switch to `terminal`.

```ini
preset=slt
base=#10141c
side=#171c25
mint=#77e0be
gold=215
```

`SLC_THEME` overrides the preset. Individual colours accept `#RRGGBB`, a palette index from 0 to 255 or `reset`. The keys are `base`, `side`, `rule`, `text`, `muted`, `mint`, `gold`, `blue`, `red` and `selected`. Changes take effect on the next launch. Colours explicitly set by a terminal application are preserved. If it sets a dark prompt background against a light theme, the default text can use the lighter colour for contrast.

### Project settings

Press `P` or right-click a project and choose **Project settings…** to set where new worktrees go, what they start from and how they are prepared. The page writes a private file for this project. A repository can propose shared values in `.slc.toml`. See [project settings](docs/projects.md).

### Keys

Click **Keys** in **Settings** or **Change keys…** on the help page to give a command another key. Type part of a name, a place or a key to find it, press Enter and then the new key. Each command is listed below the place where its key is heard. If another command of that place has the key, the page names it and asks before moving the key. If a list or page in front uses the same key, the page says which one stays first. **Add** gives a command a second key, **Remove** takes its keys away and **Default** brings its own back. **All defaults** does that for every command. Some commands have no key until you choose one, such as **Hide white space**.

Enter, Esc, Tab, the arrow keys, Ctrl+C and F6 cannot be changed, so there is always a way out of a dialog, a terminal and the window. The page also refuses keys that a terminal sends as another one, such as Ctrl+I for Tab, and names those that terminals or desktops often keep for themselves. A focused terminal passes every key to its program except F6 and the key for jumping, which works there only as a function key.

The choices apply at once and are stored in `keys.json` beside `settings.json`. Other open windows read them when they start. You can also edit the file:

```json
{
  "tabs.close": ["Ctrl+W", "Alt+W"],
  "jump.open": "F9",
  "window.saved": []
}
```

An empty list removes the key. The page shows the name to use for each command. An entry with an unknown command, a wrong key or a conflict leaves that command with its defaults, and the window says so when it starts.

## Controls

These are the keys unless you [choose others](#keys). The help page (`?`) shows the current ones.

| Keys | Action |
| --- | --- |
| ↑ ↓ or k j | Navigate the active sidebar |
| ← → or h l | Switch worktrees |
| p / - | Add a project / request removal from the shared list |
| w or + | Add a worktree |
| G / V | Filter worktrees / order, groups and details of the list |
| K | Select several worktrees |
| Alt+Left / Alt+Right | Back / forward among the places you were at |
| D | Remove the selected worktree, after a question |
| P | Open the settings of the current project |
| Tab | Switch sidebar |
| 1 / 2 / 3 or f / a / g | Focus Files / Agents / Changes |
| o | Expand or fold teams in Workspace |
| o / Backspace | Switch List and Tree / fold the parent in Changes |
| S / X | Stage or unstage / discard the selection in Changes |
| V or Shift+↑ / Shift+↓ | Select several files in Changes |
| c | Write a commit |
| Ctrl+S | Commit from the commit tab |
| Alt+A / Alt+O / Alt+X | Amend / copy the output / cancel or dismiss in the commit tab |
| b | Open the branch tab from Changes |
| f / y / u / p | Fetch / sync / pull / push on the branch tab |
| ! / o | Force push / rebase on the base branch, on the branch tab |
| b / = | Switch branch / choose the base branch, on the branch tab |
| g / s / x | Continue / skip / abort a waiting merge or rebase, on the branch tab |
| 1 / 2 / v | Take the first or second side / mark a conflict resolved, on the branch tab |
| Enter | Open the selection or attach to the selected terminal preview |
| Ctrl+P | Open a file by name, path or `path:line` |
| / | Search the contents of the worktree |
| F4 / Shift+F4 | Open the next / previous search result |
| Ctrl+F | Find text in the open file |
| F3 / Shift+F3 | Next / previous match in the file |
| e | Edit the current file |
| F2 / Del | Rename / delete the selected file in Files |
| Shift+F10 / Menu | Actions for the selected file in Files |
| + / - / 0 | Picture larger / smaller / whole |
| t | Switch the workbench palette |
| U | Show or hide usage details when available |
| M | Open Resources |
| K or Delete / d | End the selection / measure the disk in Resources |
| , | Open Settings |
| F7 / Shift+F7 | Next / previous pane |
| F12 | Jump to a place, session, tab, file or command |
| Ctrl+click | Open the file or address under the pointer in a focused terminal |
| F | Go to what a command opened |
| F6 | Move keyboard focus from the terminal to the workbench |
| [ / ] | Previous / next tab |
| v / s | Split the current tab to the right / below with another open tab |
| u | Keep only the focused pane visible |
| Shift+Left / Shift+Right | Extend or shrink a tab selection |
| Ctrl+W / x | Close the selected tabs |
| X | Reopen the tab closed last |
| b | Open the first configured tool |
| Esc | Dismiss a menu, clear a selection or show the worktree overview |
| PgUp / PgDn | Scroll a file or diff |
| Home / End | Go to the start / end of a diff or table |
| A | Review a section, the branch or a commit |
| { } / < > | Previous, next file / change in a diff |
| y / z / m | List the files of a diff / fold / mark as viewed |
| d | Show a diff side by side or unified |
| Shift+↑ / Shift+↓ | Select lines in a file or diff |
| C / N | Add a review note / open all notes |
| Y / H | Copy the selected text / send it to a session |
| Ctrl+Left / Right | Scroll a file or diff horizontally |
| m | Switch a Markdown file or table and its source |
| Shift+L | List the links of a Markdown file |
| Ctrl+G | Toggle word wrap in a file or diff |
| n | Create a shell in the active worktree |
| r | Rediscover worktrees and refresh the current view |
| Space | Toggle full width |
| W | Open the questions and permission requests that wait for you |
| ? / q | Show shortcuts / quit |

Click the worktree, tab, sidebar entry or footer control to use it. Scroll over the main view to read a file or diff. Below 100 columns only the focused sidebar appears. Below 74 columns input mode hides both sidebars. The workbench pauses input below 44 columns or 10 rows.

## Development

The Rust application lives in `src/`. The terminal-independent task store is in `crates/orchestration/`, the reader for GitHub and GitLab in `crates/forge/` and the connection to Telegram in `crates/connectors/`. All use the root lockfile. See [architecture and development decisions](docs/architecture.md) and [installation](docs/packaging.md#nixos-development-install).

The daemon owns terminal state, session lifetimes, parent links and status reports. The workbench subscribes to session metadata, requests a screen snapshot about every 800 ms during preview and consumes screen updates while attached.

Run these checks at the repository root. For interactive tests, use a private daemon socket via `SUBLINE_TERMINAL_SOCKET` and disposable sessions.

```sh
cargo fmt --all --check
cargo test --workspace --locked
# Include the private session test when a matching subline-terminald is on PATH.
cargo test --locked --test orchestration -- --include-ignored
cargo test --locked --test worktrees -- --include-ignored
cargo clippy --workspace --all-targets --locked -- -D warnings
```
