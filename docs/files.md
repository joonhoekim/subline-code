# Files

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

## Selecting text

Drag over the text of a file or a Markdown document to select it, also past the edge of the pane. Shift and a click extend the selection. With the keyboard, Shift+↓ selects the first line on screen or the line a search opened, and Shift+↑ and Shift+↓ change the selection by a line. In a diff the same keys and the mouse select [lines](changes.md#reading-diffs). Esc drops the selection.

`Y` or **Copy** copies the text as the file has it. In a document shown for reading it is the text on screen, without markup.

`H`, **Send…** or **Send to session…** in the context menu sends the selection to a session that you choose, together with its path and lines. The dialog shows the exact text and lists the sessions of this worktree first, then those of the others, which get the whole path. The text is pasted without Enter, so you can add what to do with it. The session opens afterwards. A session that asks a question or takes no paste gets nothing, and the dialog says why.

## Opening from a command

A command can show something in a window that is already open:

```sh
slc open src/main.rs:12:5
slc open src/main.rs --diff
slc open --worktree ../feature
slc open --artifact ID
```

You keep the keyboard and the tab you are on. The file gets a tab marked **•**, and the status bar shows **↗** with its name. Click that or press `F` to go there, or click **×** to dismiss it. The next command takes the same tab until you have looked at it, so many files in a row leave one tab behind. An artifact or a worktree only appears in the status bar until you go to it. `--focus` goes there at once, unless a dialog is open. Keys you type in the moment after such a change are dropped, so that words meant for a terminal do not become shortcuts.

A command in a session of a window finds that window by itself, also from a shell or a worker started there. If several windows could be meant, `slc windows` lists them and `--window` takes a layout name or number. The path must be in a project of that window. A window with an external editor open does not answer until the editor closes.

## Files named in a terminal

Hold Ctrl and click a file name in a focused terminal, such as `src/main.rs:12:5`, to open the file beside the terminal at that line. The terminal keeps the keyboard. While Ctrl is held over a name that can be opened, it is underlined. Relative names are looked for in the folder of the session and then at the top of its worktree. A name can continue on the next line and can contain spaces.

The file goes to another visible pane, one with a file if there is one. A single pane is split when it is at least 72 columns wide. In a narrower one the file takes the place of the terminal, and the terminal's tab brings it back. A file of another worktree in the window opens there. A file outside the window's projects is not opened, and the window says so.

A web address opens in the default browser, whole when it is wrapped over several rows. One whose end is below the visible rows does not open until you scroll to it. A Ctrl+click on anything else goes to the program. In a session that runs `ssh` or `mosh`, only full paths are looked for. In a Subline Terminal window, the full path of a picture opens outside the workbench, which shows no pictures.

## Pictures in a terminal

In a connected SLT session, run `subline-terminal web --title "Report" report.html` or `subline-terminal web http://localhost:3000`. Click **Open web** for a self-contained HTML snapshot or a live page. Use `subline-terminal web --inline report.html` to show local HTML immediately at half the pane height. Drag either horizontal grip to resize it. Scroll over a side margin to move the terminal. **−** folds the page into one line. Click **▸ Web** to resume. Set `web.auto_open = false` in SLT to start folded. Live URLs always require a click. SLT uses WebKit on macOS, WebView2 on Windows and Chromium or Chrome on Linux. The desktop can open the page if the viewer is unavailable. Reattaching leaves the page closed. Disconnected previews show plain text.

Inside SLT, connect to a session and try `subline-terminal image preview.png` with a PNG. The session can also use Kitty, iTerm2 inline files or Sixel. Disconnected previews and sessions with colour disabled in SLC show a marker instead. When a dock pane narrows, a standalone image at the left edge scales to fit. Mixed content and programs that track the mouse keep their grid coordinates. Click an image to inspect the pixels sent by the program. For the original resolution of a scaled preview, open the file with `subline-terminal image`.

On a local SLT host, an absolute image path or an OSC 8 file link can show a thumbnail in the empty space beside it or below it. Click the thumbnail to see the original. Clicking the link still works as usual. A label without a destination stays a label. Set `pictures.link_previews = false` in SLT to turn automatic thumbnails off.

New local shells started by the updated SLT daemon advertise Kitty graphics with `TERM_PROGRAM=subline-terminal+kitty`. If a program in an older shell says image previews are unavailable, start it with `env TERM_PROGRAM=subline-terminal+kitty` before its command. The workbench accepts both terminal names.

When a chat client captures the output of `subline-terminal image preview.png`, look for a thumbnail at the top right of the SLT pane. Click it to inspect the original. Keep the local session connected and in focus until the command confirms delivery. This sends no input to the session.

With terminal input focused, paste a picture using Cmd+V on macOS or Ctrl+Shift+V elsewhere. Check the thumbnail and the path before pressing Enter. Whether that path attaches an image depends on the receiving program.
