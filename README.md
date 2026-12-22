# subline-code

Subline Code, or `slc`, is a workbench in a terminal window. It lists your Git worktrees with the coding agents that work in them. You start agents there, answer what they ask, read what they changed, commit it and follow its pull request. It works with the keyboard and the mouse.

![A worktree with an agent at work and the diff of its change](docs/images/overview.png)

## Getting started

You need Linux or macOS, Git, a recent stable Rust toolchain, and a checkout of subline-terminal beside this one, at `../subline-terminal`. Then run this from the repository root, with the folders of your projects:

```sh
./slc . ../subline-terminal
```

It builds the program the first time and opens the workbench. The next `./slc` shows the same projects again. To have `slc` on PATH without Cargo, [build the package](docs/packaging.md). The guides write `slc` for either.

Reading files and Git works at once. Sessions run in `subline-terminald`, the daemon of subline-terminal, which goes on when you close the window. slc starts it with the first session when it finds it beside itself or on PATH. With `SLC_NO_AUTOSTART=1`, or a `SUBLINE_TERMINAL_SOCKET` of your own, you start it yourself.

`slc doctor` says what is missing on your computer and how to add it. The [hook of subline-terminal](docs/settings.md#checking-the-setup) is worth having: with it an agent tells what it does, and otherwise slc guesses.

## A first task

Click what you see, or use the keys. Press F6 first when you type in a terminal, since it gets every other key.

1. **Add a project.** Press `p`, go to its folder and choose **Add folder**.
2. **Start an agent.** Press `w` for a new worktree. Name a branch, choose an agent and type what it should do. `n` starts one in the worktree you are in.
3. **Answer it.** **1 for you** in the status bar counts what waits. Press `W` from any page to go there.
4. **Read the change.** Press `3` for **Changes** and Enter on a file. A second Enter goes into the diff. `C` writes a note on a line, and `N` lists the notes and sends them to the agent.
5. **Commit it.** `S` stages the selected file and `c` opens the commit. **Draft** has an agent write the message.
6. **Publish it.** In **Changes**, `b` shows the branch, and `p` there pushes it. `R` shows the pull request, with its checks and a button that hands a failed one to an agent.
7. **Clean up.** After the merge the same page offers **Remove worktree…**.

`?` lists the keys and F12 finds every place and command by name. Quit with `q`. The agents go on, and `slc` brings you back to them.

## Guides

| Guide | What it has |
| --- | --- |
| [Projects and worktrees](docs/worktrees.md) | Adding, arranging, preparing and removing them |
| [Sessions and agents](docs/agents.md) | Starting agents, their questions, usage limits, past conversations, handing work over |
| [Changes, reviews and commits](docs/changes.md) | Diffs, notes, staging, commits, branches, history |
| [Issues and pull requests](docs/requests.md) | GitHub and GitLab |
| [Files](docs/files.md) | Browsing, searching, editing, tables and pictures |
| [The window](docs/window.md) | Jumping, tabs, panes, quick commands, resources |
| [Settings](docs/settings.md) and [keys](docs/keys.md) | The settings page, colours, the setup check and every key |
| [Project settings](docs/projects.md) | Setup commands, environment and copied files of a project |
| [Window layouts](docs/layouts.md) | Keeping the tabs and panes of a window |
| [Tasks for workers](docs/orchestration.md) | A lead agent that gives work to others |
| [Automations](docs/automations.md) | Agents and programs at set times |
| [Browser](docs/browser.md) | Web pages for agents |
| [Ports](docs/ports.md) | Servers of a worktree |
| [Saved artifacts](docs/artifacts.md) | Snapshots of files, and visual questions |
| [Telegram](docs/telegram.md) | Messages and answers on a phone |

`slc --help` lists the commands and `slc COMMAND --help` explains one. To teach your agents the commands, run `slc skill install`.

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
