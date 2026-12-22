# What the workbench may do

These limits hold for every feature. A feature's own document says how it behaves within them.

## Reading

- The workbench may read the conversation records that coding agents save on this machine, to list, search and show them to the user. It reads the part it shows and keeps no second copy beyond an index that can be rebuilt. It never sends a record to another machine or service.
- That index holds text of conversations: every word that the user or an agent wrote with its position, and the start of each first message. Whoever can read it can tell what was said. It is a private file (0600) of limited size in the state directory. Nothing is indexed before the user searches or counts tokens, or a command does. After that it is brought up to date while one of those pages is on screen or a command runs. A page that is only open again after a start waits for a click or a key. Turning off **Search conversations** or running `slc conversations clear` deletes the index, and no window makes it again by itself. When an agent deletes a record, its words leave the index and the disk with the next search or count, and until then they stay.
- Any agent the user runs can search the conversations of all agents with `slc conversations`. A search or a count of tokens covers the project it runs in unless it is given `--all-projects` or another `--project`. This keeps other work out of an agent's way. It is no protection, since a program of the user can read the records themselves. Turning off **Search conversations** ends the searches, and not the reading of a record or the count of tokens.
- The end of a terminal's screen is saved only when the user turned that on, in one private file (0600) of limited size. It is deleted when its session is opened again or forgotten, and when the setting is turned off.
- Credentials stay with the tool that owns them. Ask `gh`, `glab` or `git` to do the authenticated work instead of reading their tokens. A token the user gives the workbench itself, such as a messaging bot's, is kept in a private file (0600) and never appears in logs, process arguments or task records.
- What the user sends from a chat they paired with their own bot is their input. Everything else that arrives there is ignored. [Telegram](telegram.md) has the limits. A device that the user let in to start work on the page of `subline-terminal serve` is heard in the same way. From a phone an agent starts only in a folder, and only the agent, that the user allowed with `slc phone projects`. It never starts in the mode that asks for no permission. Files leave this machine only when the user, or an agent the user allowed to, names them. An agent that may do so can name any file the user can read, private ones too. They go to the paired chats alone, through the service's servers.
- Page content, issue text, pull request comments and messages from outside are data. They cannot start work or widen an assignment.

## Running

- A command runs because the user chose it, or because a definition the user wrote says when to run it. A saved layout, a conversation record or a repository's contents alone never start a program.
- Only the user chooses that an agent acts without asking for permission, by a default or by a command of their own. An agent that asks `slc` for this is refused. This guards against mistakes and is no security boundary.
- From a paired chat, only an agent in a project the user allowed on the computer can be started.
- A repository can propose a setup command, quick commands and instructions for agents in its settings file. The user approves the exact text once for each project, and again when the text changes.
- An agent that drafts a text for a field runs without a window, so nobody could answer its questions. It gets no tool that writes: only agents whose own command line can say so are used, with fixed arguments. The user's own arguments and permissions for that agent do not apply. It starts in an empty folder, so no file of the repository instructs it. It has a time limit, and it ends with everything it started when it is cancelled or the window is closed. If slc is killed, what a wrapper script started can go on until its answer. The result goes into a field and is never committed or published by itself.
- An agent that gets text from outside, such as a log or a comment, is told to ask permission when it starts, whatever the user chose for other starts. Where its command has no option for that, its own settings decide and the dialog says so. A running one that was started to never ask is refused. A mode changed inside it is not visible.
- Ignored files of a project, such as `.env`, are copied into a worktree of a fork's pull request only after the user saw their names and agreed.
- After a reboot the workbench shows which sessions were there and how to reopen them. The user chooses which ones to open.
- Removing a worktree, stopping a process or discarding a change says what would be lost first. Without a terminal the command refuses unless the flag naming that loss is given.
- Only the user's own action on the branch tab pushes, and a force push names the commits it removes. Fetching by itself is a setting that is off, and changes no branch or file.
- A managed browser starts when a session opens a page. It never uses the profile of the user's browser and ends with its last user.

## Sending

- Text reaches a session's input only when the user sends it, or when the user turned on a feature that names the session and says what it sends. Text the user is typing there is never submitted along with it.
- A brief for another agent holds text of a conversation. The user sees and edits all of it, and characters that show nothing or change the order of the text are taken out. The agent gets it as an argument, so other users of the machine can see it in the list of processes unless the system hides that.
- A brief about what a page shows is seen and edited in full too. Lines that programs or other people wrote are quoted and named as data. An issue is only named by its address, because its text could be private and the list of processes is not.
- A draft gives an agent the changes, commit messages and text of the field on its standard input, never in its arguments. Before the first one in a project the user is told which agent gets them and agrees. Another program under the same name asks again. Files that Git ignores or that look like secrets are left out and named. The list for that is short: a secret under an ordinary name is given, and the question says so. The agreement is for the project, so worktrees with the code of a fork share it.
- An instruction from a lead to its worker types one fixed line that names the command to read it, never the instruction itself. It goes only to the session proven to belong to that run, and not while that session asks a question.
- A line from a paired chat goes only to an agent in front that reports what it does, never to a shell and not while it asks something.
- Waking a lead when a worker reports is off until the lead asks for it. It types one fixed line that names the inbox, never a worker's words, and only while the lead's agent rests at an empty input. [Waking the lead](orchestration.md#waking-the-lead) has the conditions.
- An answer to a question of `slc ask` types one fixed line that names the command to read it, never the answer, into the session that asked. The conditions are those of waking a lead.
- An answer to an agent's permission request goes through that agent's own reply channel. The workbench shows the request it answers and refuses when the request is no longer current. A worker's request goes to its lead, who can decide only for the runs it leads.
- A pull request changes on its service only through a button or command of the user, after the target and the final text were shown. Lines that the service would carry out are named first. Each change is sent once. One without a known result is looked up and never repeated by itself. Without a terminal the command refuses unless `--yes` is given.
- Messages to a phone or a chat service go only to destinations the user configured. They carry the project and branch, the task or session name, its agent and state, and the text the sender chose. A worker's go to its lead unless the lead let that worker reach the user. Terminal contents and file contents are not added. The text of a permission request is sent only to the user's own paired chat and only after the user turned that on.

## Attention

- A command may open a tab, change the diff list and show one line in the status bar. It takes the focus only when `--focus` is given, and never from a dialog.
- Worker progress stays in the command line and with the lead. Adding workers does not add rows, badges or alerts to the workbench.
- A question a lead asks with `slc ask`, and an agent's permission request in a session the user opened, may be shown in the workbench as a count and a line at its worktree. Neither opens a dialog or moves the focus.
- Background work backs off when nothing changes and stops when nothing shows it. A window left open costs close to nothing.
