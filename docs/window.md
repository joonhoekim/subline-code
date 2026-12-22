# The window

Press F12 or click **Jump** in the status bar for one list of projects, worktrees, sessions, open tabs, recent files, linked issues and pull requests, and commands. F12 works while a terminal has the keyboard, too, and Esc returns to it.

The list opens with the places you were at in this window, the previous one selected. F12 and Enter go back to it, and once more returns. Sessions that wait for you come next. Type letters of a name in order, or several parts separated by spaces. What you used last comes first among similar matches, and a waiting session before others. The last row looks for a file in the worktree with what you typed.

Issues and pull requests appear once the window has read them for the marks beside a worktree. Issues of another repository and other pages open in the browser.

## Quick commands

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

## Tabs and context menus

Right-click a tab, a project, a worktree, or a row in **Files**, **Agents** or **Changes** for actions on that item. For example, right-click a file to open, edit or copy its path. Right-click a worktree to start a shell there. Use the arrow keys and Enter to choose an action, or click outside the menu or press Esc to dismiss it. **Copy path** uses `pbcopy` on macOS, `wl-copy` on Wayland and `xclip` on X11.

Click one tab and Shift-click another to select the range. Ctrl-click or Alt-click toggles individual tabs. Check marks show which tabs are selected and the status bar counts them, including tabs scrolled out of view. Some terminals reserve Shift for text selection. In that case right-click the last tab and choose **Select range to here**, or press Shift+Left or Shift+Right with workbench focus.

Right-click a selected tab to close the group, close the other tabs or close everything to its right. Right-click an unselected tab to act on it separately. The **×** on the active tab, Ctrl+W and `x` close the selection. Closing tabs leaves terminal sessions running. Esc clears the selection first.

`X` or **Reopen closed tab** brings back the tab you closed last in this worktree, at the same place, then the one before. A terminal comes back while its session runs. **Pin tab** marks a tab with **◆**: closing other tabs leaves it, and it has to be unpinned before it closes. **Name tab…** gives a tab a name of its own, for example to tell two shells apart. Pins and names are part of a [saved layout](layouts.md).

Press F6 to return to the workbench before using its keyboard shortcuts. In terminal input mode Ctrl+W goes to the running program. Ctrl+Shift+W belongs to the host terminal and may close a pane or window.

## Docking

Open two tabs and drag one to a pane edge. Release inside the outline to split the pane. Each pane has its own tab bar. Click **+** in that bar to start a shell there. New files open in the focused pane. Selecting an existing file returns to its tab.

Drag along a tab bar to reorder tabs. Drop on another bar or the centre of a pane to move a tab there. The **×** closes the selected tab in that pane. Range selection, scrolling and the tab menu apply within one pane. Closing its last tab removes the pane.

Click a pane to focus it. Press F7 or Shift+F7 to move between panes and **[** or **]** to switch tabs in the focused pane. Press F6 first when typing in a terminal. Only the focused pane can attach to a session.

Dragging a divider changes the split ratio. Drag the outside borders of the centre to resize the sidebars. When space runs out, the focused pane and a combined tab bar appear. The split returns when the window grows. Press `u` to return to one pane while keeping all tabs open.

## External tools

Put an executable or a symlink to it in `$XDG_CONFIG_HOME/slc/tools/` (default `~/.config/slc/tools/`) and restart SLC. Right-click the empty tab strip to open a tool. **b** opens the first tool in filename order. Only install tools you trust.

A tool runs in the selected worktree, without a shell or arguments. It owns its window, server and storage. Standard output and error are discarded. A long-running tool can stop when its standard input reaches EOF. No tool receives a transcript or sends anything to a session automatically.

## Resources

Press `M`, click **Resources** in the status bar or right-click empty space in Agents to see what each session uses together with every program it started, the session daemon and this window. Memory on Linux is the proportional set size (PSS), which divides shared pages among the processes that use them. On macOS it is the footprint that Activity Monitor shows. 100% processor time is one processor. Click **CPU** or **Memory** to sort. Click a selected row, or press Enter, to list its programs. Sessions of workers share one row. The page measures every two seconds while it is visible.

**End…**, `K` or Delete ends the selected program or session after a question that names it. A program is asked to end first. If it is still there after four seconds, ending it again offers to use force. The daemon, this window, what it runs in and the sessions of workers cannot be ended there.

**Measure disk** or `d` adds up the worktrees of all projects in the background, and the folders in them that a build or a package manager fills again, such as `target` and `node_modules`. Nothing is measured before you ask. Select a worktree and choose **Remove…** to [remove it](worktrees.md#removing-a-worktree).

```bash
slc resources               # sessions and the daemon
slc resources --json        # every process, in bytes and percent
slc resources --disk        # worktrees of this project and their build folders
```

When memory or a disk with a worktree gets short, the status bar shows a mark such as **! Memory 1.2 GB**. Click it to open the page. **Dismiss** there hides the mark until half of the remaining space is gone, or until there was enough again in between. Each disk has its own line and its own **Dismiss**. The alert never ends anything. **Settings → Low memory** and **Low disk** set the limits or turn it off. On a small disk the limit is a tenth of its size.

## Logs

`slc logs` prints the path of the workbench's log and its last lines. `-n 100` shows more. The log keeps failures such as a layout that cannot be saved, and the place of a crash. It is a private file `slc.log` in the state directory. Past 1 MB it moves to `slc.log.old`, which replaces the one before. Contents of terminals and files, typed text and prompts are not written there. The session daemon and the terminal window have their own, shown by `subline-terminal logs`.
