# Reach slc from a phone

A Telegram bot of your own tells you what waits and takes your answers. Nothing of it runs before you set it up. It needs `curl`.

## Set up

1. Make a bot with [@BotFather](https://t.me/BotFather) and copy its token.
2. Run `slc telegram setup` and paste the token. It is not shown. `slc telegram setup < FILE` reads it from a file. There is no argument for it, because other users can read the arguments of a program.
3. Run `slc telegram service install` to listen in the background, or `slc telegram serve` to listen in a terminal until Ctrl+C.
4. Run `slc telegram pair` and send the line it shows to the bot. The code pairs one chat, works for 10 minutes and is void after 5 wrong ones.

`slc telegram status` shows the bot, the paired chats and whether something listens. `unpair CHAT` stops listening to one chat. `remove` forgets the bot with its token once the service is uninstalled.

An agent cannot set up a bot, pair a chat, allow a project, turn on permissions, let agents send files or install the service. This guards against mistakes. A program that runs as you can change the same files.

## In the chat

| Message | Result |
| --- | --- |
| `/waiting` | Everything that waits for you, with buttons where you can answer |
| `/sessions` | The sessions you opened and what they do. Those of workers are left out |
| `/send 12 TEXT` | Types one line and Enter into session 12, if an agent is in front there. A shell never gets it |
| `/projects` | Where you can start an agent |
| `/new 1 TEXT` | Starts the agent of project 1 with this instruction |
| A picture or file with one of these two lines below it | Does the same, with the file's path after the text |

The numbers are those of the last `/sessions` or `/projects` in this chat. Where a number means something else by now, slc asks you to send that first. The agent needs its hook (`subline-terminal hook`) for `/send`, as a permission prompt would look like rest without one.

A [question to you](orchestration.md#questions-to-the-user) arrives by itself, once. Press an option or reply to the message with your own words. The answer reaches the asker as one from the workbench does, also when no window is open.

Allow each project on the computer first, with the agent that is started there:

```sh
slc phone projects add ~/work/shop --agent claude
```

The agent is one of `slc agent list` that takes a first instruction. Add a folder once more to allow another agent there. The page of `subline-terminal serve --start` starts work from the same list, there also on a new branch in a worktree of its own. The agent starts with the model, effort and permissions you set for it (`slc agent defaults`), except for the mode that never asks for permission and the arguments that do the same. Those count only for agents you start at the computer. Other arguments still apply. An agent whose command in `agents.json` never asks is refused. Where you set no permissions, an agent that can be told to ask on its command line is told so, also when its own settings turn the questions off. Single tools that those settings allow without asking still run.

## While an agent works

The answer to `/send` and `/new` is one message that changes while the agent works: that it works and for how long, that it waits for you, and how it ended. When it took more than a minute, a new message tells the end, as a changed one makes no sound.

**Stop** below it presses the key that stops the agent, which is Esc. slc knows it for Claude Code, Codex, Gemini and OpenCode, and other agents get no button. The button comes once the agent took your line, and the key is pressed only while that same work goes on. It is refused while the agent asks for a permission, as the key would answer that. Once the agent took something else, from the phone or at the computer, the message says so and its button is void.

The agent needs its hook for this too. After a restart of the server older messages say that slc does not follow them any more. The agent goes on.

## Pictures and files

Send a picture or file with `/send NUMBER TEXT` or `/new NUMBER TEXT` as its caption, or as a reply to a question. slc checks the line first, then gets the file, keeps it where only you can read it and gives the agent its path. The copy is deleted after 7 days.

- **Where a picture was taken is removed from it before it is kept.** That holds for JPEG, PNG, WebP, HEIC, AVIF and TIFF pictures and MP4 and MOV videos, and the answer says so. A damaged one is refused. Other files stay as they are, and of a picture or video among them the answer says that it may tell the place. Telegram has the original.
- A bot can get files up to 20 MB.
- Of several files sent together only the one with the caption is taken.

To get files on the phone, name them on the computer:

```sh
slc telegram send report.pdf shot.png --text 'The new front page'
```

They go to every paired chat and to nobody else, up to 10 at a time and 50 MB each. Only regular files that were named are sent, never a folder. A picture is sent as it is, with the place in it if it has one. An agent can run this once you allow it with `slc telegram files on`. That is for any file you can read, also one outside its project, a `.env` or a key: slc looks at the name alone and follows links. So turn it on only for agents you would let read those. The setting guards against mistakes, as a program that runs as you can change it. A worker cannot send files, as its messages go to its lead.

## Permission requests

At first the phone only hears that a session waits for a permission, without what it is about. To answer from there, turn it on:

```sh
slc telegram permissions on
```

Then the whole request comes to every paired chat, with control characters and those that change the direction of text written as codes. Buttons allow it once, take one of the agent's lasting choices or deny it. Reply with `deny` and a reason to say why. This needs `agents.hold_permissions` in subline-terminal, as the [card in the workbench](orchestration.md#permission-requests-on-the-same-card) does.

The buttons are below the end of the request, work once and end with it. slc reads the request again before it answers and refuses one that changed or is over. One that needs more than 8 messages, or that asks several questions at once, has to be answered on the computer. A worker's request goes to its lead and never to the phone. `permissions off` also voids buttons already sent.

## What protects it

- Only paired private chats are heard. Groups, other people and other bots get no answer at all.
- A button works once and for 30 minutes. A question answered elsewhere in the meantime is refused.
- `/send` and `/new` are refused when they arrive more than 5 minutes late, as after a night without a network. Nothing is done twice.
- `/send` stops when somebody types in that session or when it asks for a permission.
- A file from anybody but a paired chat is not even fetched, and neither is one whose line would be refused.
- A line that starts with `!` is refused, as agents run it in a shell without asking.
- A forwarded message is not read. Somebody else may have written it.
- Buttons, replies and numbers count only for the bot and the chat they were sent in.
- `slc telegram log` lists what was done from the phone and which files went to it, and why something was not. It is written before anything is done and stays on this computer.
- The token is in a private file of the state directory. It goes to `curl` on its stdin and never into a log.

Messages pass through Telegram's servers, which can read what a bot sends and receives. What goes there: questions with their options and your answers, your instructions, the names of sessions, projects and branches, which agent runs in a session and whether it works or waits, and why something was not done, which can name a folder. Files you send in either direction go there too. Screens do not go there, and permission requests only when you turn them on. A request can hold parts of files, such as an edit.

## The service

`slc telegram service install` writes a systemd user unit, or a launchd agent on macOS, and starts it. It keeps the `PATH` and the slc directories of the shell you ran it in. Run it again after you change those. `slc telegram service uninstall` stops it and removes the file. On Linux it runs while you are logged in, unless lingering is on for your user.

One bot has one listener. Another program that reads the same bot takes turns with this one and loses messages, so make a bot for slc alone.
