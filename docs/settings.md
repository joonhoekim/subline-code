# Settings

Click **Settings** at the right end of the status bar, even with no projects open. With workbench focus, press `,` to open it. Press F6 first if typing in a terminal. Click an option to preview it. **Apply** saves defaults for this and future windows. **Cancel**, **×** or Esc restores the previous view. **Defaults** resets the preview. Use Tab or ↑/↓ to move, ←/→ to choose, `r` to reset and Enter to apply.

- **Terminal colours** controls the default text and background in live terminals and previews. **Follow workspace** uses the current workbench palette and is the default. **Original** keeps the host terminal colours. **Custom** shows a separate **Terminal theme** chooser. Click its swatches to preview a palette without changing the rest of the workbench.
- **Shortcut hints** shows shaded key labels beside actions while the workbench has focus. Shortcuts stay active when the hints are hidden. Click **Keys** or press `?` for the list.
- **Tree guides** shows connecting lines in Workspace. Hiding them keeps the same indentation and click targets.
- **Usage limits** shows the available usage reports in the status bar.
- **Motion** animates session activity and operations in progress. Turn it off to keep both marks and text still, including previews.
- **Activity style** defaults to Orbit. Click the sample or press Space on its row to compare all eight styles. Click a style or select it with the arrow keys and Enter. Use the arrows beside the sample to cycle through styles. Click **Apply** to save.
- **Working text** defaults to Highlight. Colour travels across working session names and tab titles. In Overview and Agents it follows the session’s report, or the state label when there is no report. Folder searches, imports and worktree creation use the same effect.
- **Waiting text** defaults to Breathe. A steady **?** and a warm tint distinguish a session waiting for input. Other inactive sessions stay still.
- Click either text sample or press Space to compare Highlight, Aurora, Breathe, Echo, Reveal and Finish on a sentence. Choose **Off** to disable just that text effect. Click **Back** or press Esc to leave the gallery without choosing. In a short window, use **More ↓** or the mouse wheel to see the last settings.
- **Hidden files** and **Ignored files** set what the tree in Files shows at first.
- **Follow open file** selects the file of the active tab in Files.
- **Read Markdown** opens Markdown files for reading rather than as source. Use **Read** or `m` to change one tab.
- **Fetch by itself** asks the remotes for new commits every 5, 15, 30 or 60 minutes while **Changes** or a [branch tab](changes.md#branches-and-remotes) shows the repository. It is off by default.
- **Low memory** and **Low disk** set when the status bar marks a [shortage](window.md#resources). The defaults are 5% of the memory and 5 GB.
- **Keep last screens** saves the end of each session to read [after a reboot](agents.md#after-a-reboot).
- **Search conversations** allows an index for [searching past conversations](agents.md#searching-past-conversations). Turning it off deletes the index.
- **Side by side diffs** opens diffs in two columns where there is room.
- **Pull request marks** shows the pull request of each worktree in the list.
- **Worktree order**, **Worktree groups**, **Worktrees shown** and **Worktree details** set how [the list of worktrees](worktrees.md#finding-and-arranging-worktrees) starts.
- **Word wrap** sets the starting view of new file tabs. Use **Wrap** or Ctrl+G to change one tab.

The workbench stores these preferences in `$XDG_CONFIG_HOME/slc/settings.json` or `~/.config/slc/settings.json`. Other open windows keep their settings until restarted.

## Colours

In **Settings**, click the colour swatches beside **Theme** or press Space on that row. The chooser shows each palette on its own background. Click one, or use the arrow keys to preview and Enter to select. **Back** or Esc restores the previous preview. Click **Apply** to save.

**Midnight**, **Ember** and **Orchid** are dark palettes. **Glacier**, **Paper** and **Sage** are light palettes. The same names in lowercase work as presets in `theme.conf` and `SLC_THEME`.

Choose **SLT** for the terminal palette, **Dark** for the original workbench palette or **ANSI** for host colours. **Auto** follows the preset in `$XDG_CONFIG_HOME/slc/theme.conf` or `~/.config/slc/theme.conf`. Press `t` to switch the theme temporarily in this window.

- `slt` reads the configured subline-terminal foreground, background and palette on first use. This is the starting preset. If the command is unavailable, the workbench uses the bundled subline-terminal palette.
- `terminal` uses the host terminal's foreground, background and ANSI colours. Try it with `SLC_THEME=terminal slc`.

Existing configurations with `preset=default` keep the original workbench RGB palette and can still switch to `terminal`.

```ini
preset=slt
base=#10141c
side=#171c25
mint=#77e0be
gold=215
```

`SLC_THEME` overrides the preset. Individual colours accept `#RRGGBB`, a palette index from 0 to 255 or `reset`. The keys are `base`, `side`, `rule`, `text`, `muted`, `mint`, `gold`, `blue`, `red` and `selected`. Changes take effect on the next launch. Colours explicitly set by a terminal application are preserved. If it sets a dark prompt background against a light theme, the default text can use the lighter colour for contrast.

## Project settings

Press `P` or right-click a project and choose **Project settings…** to set where new worktrees go, what they start from and how they are prepared. The page writes a private file for this project. A repository can propose shared values in `.slc.toml`. See [project settings](projects.md).

## Keys

Click **Keys** in **Settings** or **Change keys…** on the help page to give a command another key. Type part of a name, a place or a key to find it, press Enter and then the new key. Each command is listed below the place where its key is heard. If another command of that place has the key, the page names it and asks before moving the key. If a list or page in front uses the same key, the page says which one stays first. **Add** gives a command a second key, **Remove** takes its keys away and **Default** brings its own back. **All defaults** does that for every command. Some commands have no key until you choose one, such as **Hide white space**.

Enter, Esc, Tab, the arrow keys, Ctrl+C and F6 cannot be changed, so there is always a way out of a dialog, a terminal and the window. The page also refuses keys that a terminal sends as another one, such as Ctrl+I for Tab, and names those that terminals or desktops often keep for themselves. A focused terminal passes every key to its program except F6 and the key for jumping, which works there only as a function key.

The choices apply at once and are stored in `keys.json` beside `settings.json`. Other open windows read them when they start. You can also edit the file:

```json
{
  "tabs.close": ["Ctrl+W", "Alt+W"],
  "jump.open": "F9",
  "window.saved": []
}
```

An empty list removes the key. The page shows the name to use for each command. An entry with an unknown command, a wrong key or a conflict leaves that command with its defaults, and the window says so when it starts.

## Checking the setup

`slc doctor` looks at what slc and its agents need: programs and their versions, the hook of each agent, the skills, the session daemon, notifications and push messages, automations, and folders that have to be private. It changes nothing. Each problem comes with the command that puts it right, and with `--json` the result is for a program. The command ends with 1 when there is a problem. A hook that you never set is a note, and does not count as one. One that lacks events, or that calls a program that is gone or from another version, is a problem.

The same list opens with **Setup** in the settings, or `s` there. Where a program can make the change, such as putting in a hook or updating a skill, the page has a button. It first shows the exact change to each file. Only the change you saw is made, so if a file has changed meanwhile, the page shows it again. `r` checks again. Both keys can be changed like any other.

The hook of an agent tells slc what the agent does. Without it, the state is guessed from the screen. `subline-terminal hook claude --install` puts it in from a shell and `--remove` takes it out. Both keep the rest of the file with its comments, and a copy of the file as it was.
