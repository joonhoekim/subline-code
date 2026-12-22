# Projects and their worktrees

How a project prepares its worktrees, what the repository may propose and what a removal checks.

## Project settings

Settings belong to the main checkout and apply to all its worktrees. There are two files.

- **Private.** `$XDG_CONFIG_HOME/slc/projects/NAME-HASH/settings.toml`, or below `~/.config/slc`. Only you can read it. The page and `slc project settings set` write here.
- **Shared.** `.slc.toml` in the main checkout, which a team can commit. `--shared` writes here. The file in a linked worktree is not read, so a branch under review cannot change the settings.

A private value wins over a shared one, key by key. For `env` this holds for each variable.

| Key | Meaning | Default |
| --- | --- | --- |
| `base` | Commit, branch or tag where a new branch starts | HEAD of the source checkout |
| `worktrees` | Folder for a new worktree, relative to the main checkout, with `{project}` and `{branch}` | `../{project}-{branch}` |
| `copy` | Ignored files to copy into a new worktree, as `.gitignore` patterns | none |
| `copy_limit_mb` | Ask before copying more than this | 1024 |
| `setup` | Shell commands to run in a new worktree | none |
| `wait_for_setup` | Start an agent only after the setup command succeeded | true |
| `archive` | Shell commands to run before a worktree is removed | none |
| `env` | Variables for the sessions slc starts in this project | none |

```toml
base = "main"
worktrees = "../trees/{branch}"
copy = [".env", "config/*.local"]
setup = """
npm ci
npm run build
"""

[env]
PORT = "3000"
```

```sh
slc project settings                      # every key with value, source and meaning
slc project settings list --json
slc project settings get copy
slc project settings set copy .env 'config/*.local'
slc project settings set env.PORT 3000
slc project settings set base main --shared
slc project settings unset base
```

A value that cannot be used is reported with file, line and key, and the rest of the file still applies. Unknown keys are listed and kept. Editing through slc leaves comments and order alone.

A shared folder may start with one `../`, next to the main checkout. A private one can be anywhere.

### How agents start

The table `[agents.NAME]` holds the options an agent starts with in this project. `NAME` is its name in `slc agent list`.

```toml
[agents.claude]
model = "opus"
effort = "high"
permissions = "plan"
args = ["--add-dir", "../shared"]

[agents.claude.env]
MAX_THINKING_TOKENS = "8000"
```

An option comes from the first place that has it: the choice made for one start, the private file, `.slc.toml`, then `~/.config/slc/defaults.toml` for every project. An empty text means the agent's own default. Variables are merged one by one, and come after those in `env`.

`.slc.toml` may set only `model` and `effort`. Anything else there is reported and ignored, because arguments, variables and permissions decide what an agent runs without a question. `slc agent set` and `slc agent defaults` edit and show these tables, and so does **Options** in the dialog for a new session.

### Instructions for agents

The table `[instructions.NAME]` holds what a button that hands something to an agent says, and which agent it offers first.

```toml
[instructions.commit-message]
agent = "codex"
text = """
Write a commit message in the imperative.
Name the ticket when the branch has one."""
```

| Name | Used for |
| --- | --- |
| `commit-message` | The draft of a commit message |
| `pull-request` | The draft of a title and description |
| `failed-commit` | A commit that a hook or Git refused |
| `failed-git` | A push, pull or another command that failed |
| `conflicts` | Files in conflict |
| `failed-checks` | Failed checks of a pull request |
| `review-comments` | Review comments |
| `issue` | An issue |

A text comes from the first place that has it: the private file, `.slc.toml` once you approved it, `~/.config/slc/defaults.toml`, then the built-in one. It has up to 16 KB. The facts, such as the output of a hook, always follow below it, so a text needs no placeholders and cannot remove the note that quoted lines are data. An empty `agent` in the private file takes back the choice made for every project.

`.slc.toml` may set only `text`. Until you approve it, the text that would apply without it is used, and the dialog says that another one waits.

## Approving what a repository proposes

A `setup` or `archive` command and the variables in `.slc.toml` do nothing until you approve their exact text. Variables need it because some of them make other programs run. The same holds for its [instructions for agents](#instructions-for-agents), which are approved one by one. The approval is kept in the state directory for this project. A changed text asks again.

- In the workbench the text is shown in full. The key is `a`, never Enter, and it works only after the last line was on the screen.
- In a terminal, `slc project settings approve setup` shows the text and waits for `yes`. The name of an instruction is `instructions.NAME`.
- Without a terminal, `--text` or `--approve-setup` must repeat the text exactly. An agent should ask the user first. No flag approves whatever is there.

Your own file needs no approval.

## Creating a worktree

Nothing is created until every question has an answer. Then Git makes the worktree, the files are copied, and the sessions start.

**Copying.** Git decides which files match a pattern, and only ignored files count. Other repositories inside the checkout, links that leave it and special files are left out and named. Nothing in the new worktree is replaced. Files keep their permissions and share their blocks where the file system can. More than `copy_limit_mb`, or 50,000 files, asks first. Without a terminal the command needs `--copy-all` or `--no-copy`.

A worktree for a pull request from a fork gets none of these files, because they can hold secrets and the code beside them is from somebody without access to the project. A mark in Git's private folder of the worktree remembers that. **Run setup** and `slc worktree setup` name the files and copy them when the user agrees, before the setup command runs. Without a terminal the command needs `--copy` or `--no-copy`.

**Setup.** The command runs with `sh -e`, so it stops at the first line that fails. It is left out of a worktree for a pull request from a fork, because most setup commands run code from the checkout. After reading the commits, run `slc worktree setup`. It can read `SLC_MAIN_CHECKOUT`, `SLC_WORKTREE` and `SLC_BRANCH`. A waiting agent takes over the same session afterwards. A failed setup offers `r` to run it again, `c` to go on and `q` to close. The session is a plain shell script, so it survives the workbench.

**Starting a program.** `--agent NAME` starts a known agent with `--prompt TEXT` or `--prompt-file FILE` as an argument. Nothing is typed into a session. `-- PROGRAM ARGS` starts anything else. The new path goes to standard output, everything else to standard error. If a session cannot start, the worktree stays and the command fails.

## Removing a worktree

`slc worktree remove FOLDER` looks first. Each kind of loss has a flag, and without a terminal the command refuses until every flag it names is given.

| Loss | Flag |
| --- | --- |
| Uncommitted and untracked files, and edits hidden with `skip-worktree` or `assume-unchanged` | `--discard-changes` |
| Commits on no remote, no tag and no other branch, on a detached HEAD or with `--delete-branch` | `--discard-commits` |
| Repositories of submodules, which go with the worktree | `--discard-submodules` |
| Ignored files filled in by hand, such as `.env`, that differ from the main checkout, and ignored repositories with work that no remote has | `--discard-ignored` |
| Running sessions | `--end-sessions` |
| Open slc tasks | `--abandon-tasks` |
| What an interrupted removal left in the folder | `--delete-leftover` |

Stashes and the branch stay in the repository. The answer mentions them. It also names other ignored files and folders, which go with the worktree and need no flag. Build output such as `node_modules`, or `target` beside a `Cargo.toml`, goes without a word. Ignored folders are searched for personal files and repositories three levels deep, without `node_modules`.

The state is checked again just before the removal, after the sessions ended and after the archive command. Anything new stops it, so an archive command that writes a file has to be confirmed once more. A failing archive command stops it too, unless you choose to skip it.

The main checkout, a locked worktree, one that contains another worktree and a path that leads through a link are refused. So is a folder with something mounted inside, because deleting would go on into the mounted folder. That check needs Linux.

Only `git worktree remove` deletes the folder. If it is interrupted, run the removal again. It names what is left and continues once you confirm it. slc deletes files itself only where Git has already dropped its entry and the folder is still the same one.
