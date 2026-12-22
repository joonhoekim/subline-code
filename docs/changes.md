# Changes, reviews and commits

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

![Source control with the selected path's diff](images/overview.png)

## Reading diffs

A diff shows the old and new line numbers, the changed words within a line and the colours of the file's language. It names renames, changed modes, binary files, submodules and a missing newline at the end. Conflicts show the marks of both sides. Up to 16 MiB or 200,000 lines are read at a time. A line at the end says when there is more.

Click **Review** in **Changes** or press `A` to read all files of a section, of the branch or of a recent commit in one tab. **Review all** in the menu of a section heading and **All** above the diff of one file do the same. In this tab:

- Click the name of a file or press `z` to fold it. `{` and `}` go to the previous and next file, `<` and `>` to the previous and next change. **Files** or `y` lists the files to jump to.
- **Viewed** or `m` marks a file as read and folds it. When its changes differ later, it opens again and says **Changed**.
- A refresh keeps the text you are reading in place while files change around it.

- Click **↑ 20**, **↓ 20** or **All** between two parts of a file to show the unchanged lines there, or press Enter on that row. `Z` shows the whole file and folds it back.
- **Diff view…** in the `⋯` menu, or **Jump** (F12), has **Hide white space changes**. The diff then says how many lines that concerns, and **Space hidden** above it shows them again. Staging, notes, line counts and **Viewed** always go by the real changes.

**Split** or `d` puts old and new text side by side in a pane of at least 90 columns. **Wrap** wraps long lines. **Settings** has the defaults for new tabs. `⋯` above a diff has all actions, also in a small window. The ways to show it are under **Diff view…**.

Click a line or press Enter to move through a diff with ↑ and ↓. Side by side, ← and → choose the text. Drag, Shift-click or Shift+↑↓ selects lines. Esc drops the selection and then returns the keys to the workbench.

## History

Choose **All commits…** at the end of the list under **Review** (`A`), or **History** under **Jump** (F12), for the commits of all branches and tags as a graph. **All branches** or `o` changes between them and what is checked out. The list reads further as you move down it, so it opens at once in a repository with hundreds of thousands of commits. It follows branches that move while it is open.

- Enter shows the changes of the selected commit in one tab. **Message** above them leads back to it.
- Space shows the whole message, `y` copies the ID and `w` starts a new worktree at this commit. The context menu has the same actions.
- `/` searches. Words match the message, and `"quoted words"` match as they are. `author:NAME` and `path:NAME` narrow it, also together, and a commit ID starts the list there. Esc clears the search. A search reads the whole history, so it takes seconds in a very large one. Its results appear as they are found.

**File history** in the context menu of a file lists the commits of that file, also under its former names. Rewriting history is left to Git.

## Blame

**Blame** above a file, or **Blame this line** in the ⋯ menu of a diff, shows the commit, author and age of each line. A removed line in a diff opens the version it was removed from. The commit of the selected line is shown below.

- Enter opens the changes of that commit at this file and `y` copies its ID.
- `p` shows the file as it was before that commit, to go further back.

Lines that are not committed yet say **new**. Commits listed in `.git-blame-ignore-revs` at the root of the repository are skipped, and the page says so. Files of up to 8 MiB and 100,000 lines are shown.

## Review notes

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

## Staging and discarding

Click **+** at the end of a row to stage a file, a folder or a whole section, and **−** to take it out again. The bar at the bottom of the panel does the same for the selected row. Ctrl-click or Alt-click files to select several, or Shift-click for a range. With the keyboard, `V` selects a file, Shift+↑ and Shift+↓ extend the selection and Esc clears it. `S` stages the selection, or unstages it when it is staged. The context menu has the same actions.

**Discard** or `X` returns files under **Changes** to their staged version and removes new files. A dialog names the files first. Their current contents go to the system trash through `gio`, `trash-put` or `trash`. Without one of these programs the dialog says that the contents are lost for good, and a file that changes while the dialog is open stays.

- Staging a conflicted file marks it as resolved. The workbench asks first if lines such as `<<<<<<<` remain.
- Unstaging during a merge asks first, because the merge commit would lack those changes.
- A submodule is staged at its current commit. Commit or discard changes inside it from its own checkout.
- When another Git command holds the index, the panel says so and offers **Retry**. The workbench never removes `index.lock`.

## Committing

Click **Commit** at the bottom of **Changes** or press `c` to open the commit tab. It has a message for each worktree and lists the staged files. In a folder with several repositories, select a row of the one to commit first. Enter starts a new line and Ctrl+S commits. The counter shows the length of the first line, in gold above 50 characters and in red above 72. Drafts are kept across restarts. Esc returns the keys to the workbench, and Enter or a click goes back to the message.

If an agent has staged something since the list was drawn, the tab names the difference and commits nothing until you ask again. As with `git commit` in a shell, files staged while a hook runs become part of the commit. The tab names them afterwards, so that you can amend.

- Hooks run in the background with their output in the tab. **Cancel commit** or Alt+X ends the hook and everything it started. After a failure the whole output stays, up to about 5,500 lines. Scroll it with the wheel or PgUp and PgDn, or copy it with Alt+O.
- **Amend** or Alt+A loads the message of the last commit and sets your draft aside. The workbench asks first if a remote branch already has that commit.
- Hooks and signing programs get no terminal, so they cannot ask for a passphrase in the workbench. A graphical prompt still works. Otherwise unlock the key in a shell first, for example with `ssh-add`.
- During a merge, cherry-pick or squash the message starts with the one Git prepared.
- Lines that begin with `#` are part of the message.

## Branches and remotes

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

Fetching by itself is off. **Fetch by itself** in [Settings](settings.md) sets the minutes between fetches. It covers the repositories shown in **Changes** or on a branch tab, never asks for a password and shows a failure on the tab only. The worktrees and windows of a repository share one fetch, and it ends when you start a task of your own.
