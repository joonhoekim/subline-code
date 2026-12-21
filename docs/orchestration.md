# Local task orchestration

A task belongs to a worktree. Each attempt is a run in a fresh subline-terminal session. Multiple tasks can share a worktree. A task can have only one current run awaiting launch, working or under review.

When started inside a local terminal session, the member appears under the calling session. It reports working at launch, waiting for an unanswered question, working again when the member receives the answer and done on submission for review. The session note contains the task number. Questions and evidence stay in the task view. A missing terminal connection does not undo a task update.

The workbench resolves the member's task number to its goal locally. The member brief asks for a short working title when the work changes. An explicit status note takes the place of the goal in the tab and workspace until the next report.

Open **Agents** with `2` to see the active worktree's tasks above its sessions. Tasks with unanswered questions come first. Open a task in a centre tab to read its questions, delivery status, evidence and earlier attempts. The view is read-only. Use the CLI for decisions, even with the TUI closed.

![A question and a report awaiting review in one worktree](images/tasks.png)

## Lead commands

From the checkout, run `./slc task --help`. The following example assumes the first task, run and question in a new database. Use the IDs printed by each command. Add `--repo DIR` to `new` or `list` to select another worktree.

```sh
./slc task new 'Keep focus on the active tab after closing its neighbour' \
  --owner tabs --files 'src/workspace.rs and src/tests.rs' \
  --expect 'Report the failing case and test result' --request tabs-1
./slc task start T1 --request tabs-run-1 -- PROGRAM ARG
./slc task list
./slc task show T1
./slc task reply Q1 'Keep the same tab selected'
./slc task show T1
./slc task accept R1 'Verified the regression test and the keyboard behaviour'
```

Replace `PROGRAM ARG` with a trusted local member program and its arguments. The launcher uses a compatible local daemon and can [start it on demand](packaging.md). The program receives the assignment as its final argument. Use a standalone `'{brief}'` argument to choose another position. The brief includes the goal, worktree, scope, expected evidence, IDs and exact commands. It is visible in process arguments, so keep secrets out of it.

## Member commands

Use the command prefix provided in the first prompt. It includes an absolute executable and a per-run `--via` socket. The socket works for descendants of the launch supervisor even when a shell filters environment variables. It lasts for the member process's lifetime. Shells that preserve the session environment can also use the following form.

```sh
"$SUBLINE_CODE_BIN" context --run R1
"$SUBLINE_CODE_BIN" ask 'Which tab should retain focus?' --request focus-1
"$SUBLINE_CODE_BIN" wait Q1 --timeout 60
"$SUBLINE_CODE_BIN" ack Q1
"$SUBLINE_CODE_BIN" finish 'Preserved selection' --evidence 'Added and ran the tab focus regression test' --request final
```

A reply stays in SQLite until read and remains available for repeated reads. The member must call `wait` to receive it. Repeat after a timeout. The CLI records delivery after writing the answer to stdout. Use `ack` after reading it. Every question must be acknowledged before `finish` can submit the result for review. There is no automatic wake-up or terminal input injection.

## Recovery and review

- Use a unique `--request KEY` for each write you may retry. The same caller can repeat identical input with the same key. The store commits the operation and its receipt together. A repeated start never launches a second process. Reusing a key for different input fails.
- `starting` means registration is pending or the launch could not be confirmed. `running` means a member registered. Neither state proves the process is alive. Check the actual session and working directory before reassigning. Session numbers can be reused.
- A known launch failure or an observed exit without a report leaves the run `stopped`. If the supervisor disappears, the lead must check what is still running. Silent sessions never trigger automatic retries.
- Review the changes and evidence before using `task accept R1 'NOTE'`. This closes the task. To request changes or retire a stalled run, use `task stop R1 'REASON'`. **Stop revokes the binding and leaves the process alone.** Check for unfinished edits and end the old process separately as needed. Start the same task again with a new request key. The replacement can read earlier decisions and evidence through `context`. Old runs cannot report on the replacement.

## Storage and trust

The Rust library in `crates/orchestration/` owns the state transitions and SQLite transactions. The CLI handles launch and supervision. Subline-terminal owns the terminal sessions. The TUI reads the same database. The library has no terminal or UI dependencies.

The database is `tasks.sqlite3` under `$XDG_STATE_HOME/subline-code` (default `~/.local/state/subline-code`) on Linux or `~/Library/Application Support/subline-code` on macOS. To isolate a run, set `SUBLINE_CODE_STATE_DIR` to an absolute private directory with mode 0700 for both the CLI and TUI. Worktrees are identified by canonical directory paths.

SQLite stores assignments, questions, answers, evidence, decisions and request receipts. The launcher exchanges a single-use ticket for a member credential at registration. Only fingerprints of these credentials are stored in the database. Terminal buffers and full transcripts stay outside it.

Use trusted programs under one local OS account. The binding checks prevent accidental cross-run writes. Anyone with direct access to the database or an unbound lead CLI can change task state. File scope is guidance for the member. The launcher provides no filesystem sandbox.
