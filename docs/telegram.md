# Reach slc from a phone

A Telegram bot of your own tells you what waits and takes your answers. Nothing of it runs before you set it up. It needs `curl`.

## Set up

1. Make a bot with [@BotFather](https://t.me/BotFather) and copy its token.
2. Run `slc telegram setup` and paste the token. It is not shown. `slc telegram setup < FILE` reads it from a file. There is no argument for it, because other users can read the arguments of a program.
3. Run `slc telegram service install` to listen in the background, or `slc telegram serve` to listen in a terminal until Ctrl+C.
4. Run `slc telegram pair` and send the line it shows to the bot. The code pairs one chat, works for 10 minutes and is void after 5 wrong ones.

`slc telegram status` shows the bot, the paired chats and whether something listens. `unpair CHAT` stops listening to one chat. `remove` forgets the bot with its token once the service is uninstalled.

An agent cannot set up a bot, pair a chat, allow a project or install the service. This guards against mistakes. A program that runs as you can change the same files.

## In the chat

| Message | Result |
| --- | --- |
| `/waiting` | Everything that waits for you, with buttons where you can answer |
| `/sessions` | The sessions you opened and what they do. Those of workers are left out |
| `/send 12 TEXT` | Types one line and Enter into session 12, if an agent runs there. A shell never gets it |
| `/projects` | Where you can start an agent |
| `/new 1 TEXT` | Starts the agent of project 1 with this instruction |

A [question to you](orchestration.md#questions-to-the-user) arrives by itself, once. Press an option or reply to the message with your own words. The answer reaches the asker as one from the workbench does, also when no window is open.

Allow each project on the computer first, with the agent that is started there:

```sh
slc telegram projects add ~/work/shop --agent claude
```

## What protects it

- Only paired private chats are heard. Groups, other people and other bots get no answer at all.
- A button works once and for 30 minutes. A question answered elsewhere in the meantime is refused.
- `/send` and `/new` are refused when they arrive more than 5 minutes late, as after a night without a network. Nothing is done twice.
- `/send` stops when somebody types in that session or when it asks for a permission.
- `slc telegram log` lists what was done from the phone, and why something was not. It is written before anything is done and stays on this computer.
- The token is in a private file of the state directory. It goes to `curl` on its stdin and never into a log.

Messages pass through Telegram's servers, which can read what a bot sends and receives. Questions and their answers, names of sessions and projects, and your instructions go there. Screens, files and permission requests do not.

## The service

`slc telegram service install` writes a systemd user unit, or a launchd agent on macOS, and starts it. It keeps the `PATH` and the slc directories of the shell you ran it in. Run it again after you change those. `slc telegram service uninstall` stops it and removes the file. On Linux it runs while you are logged in, unless lingering is on for your user.

One bot has one listener. Another program that reads the same bot takes turns with this one and loses messages, so make a bot for slc alone.
