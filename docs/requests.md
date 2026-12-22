# Issues and pull requests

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
| **Create a pull request…** | For a branch without one. The title and the text come from its commits and the repository's template. The branch has to be pushed, which its [branch tab](changes.md#branches-and-remotes) does. |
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
