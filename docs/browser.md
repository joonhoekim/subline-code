# Managed browser

`slc browser` opens a web page, reads it as text and acts on it. Any shell or agent in a worktree can use it. `slc browser --help` lists every command.

```sh
slc browser open http://localhost:3000
slc browser snapshot --interactive
slc browser fill @e1 'Ada'
slc browser click @e2
slc browser snapshot
slc browser screenshot page.png
```

## Whose browser it is

- The sessions of a worktree share one browser. It starts with `open`, has a fresh profile and shows no window unless you add `--window`. Other worktrees have their own. Commands from outside a checkout use the current folder. `--repo DIR` before the command names another worktree.
- It ends when the last session that used it ends or runs `slc browser close`. After 60 minutes without a command it ends in any case. Set `SUBLINE_CODE_BROWSER_IDLE_MINUTES` before `open` to change that. A shell outside a subline-terminal session comes and goes with each command, so a browser it used stays until it is closed or idle.
- The sessions share the current tab as well. When another session has moved it to a page yours has not seen, your next click, text or key is refused once, so that a selector never acts on a page you did not mean. Start with `slc browser tab new URL` to keep the page of the other session, though the tab you open is then the current one for both.
- `slc browser list` shows every managed browser with its worktree, page, users and idle time. `slc browser close --force` ends one that others still use. `slc browser close ID --force` ends the one of another worktree.
- An assigned worker has a browser of its own. It ends when the run is accepted or stopped, and [the lead can take over its tab](orchestration.md#handing-off-a-live-tab).

`slc browser show` lets you look without disturbing the work. It draws a picture of the page in the terminal, or brings the window to the front if there is one. It never scrolls, moves the focus or keeps the browser alive. `show ID` works for a worker's browser too.

## References

A snapshot gives each element that can be used a reference such as `@e3`. It means that one element for as long as the page has it. If the element is gone or has another role or name, the command does nothing and asks for a new snapshot. Later snapshots keep the numbers of elements that stayed.

Commands also take CSS selectors. The first match counts, in the page and its open shadow roots and then in its frames. The answer says when there were more.

Read a part of a large page with `snapshot TARGET`, `--depth N` or `--interactive`. Output stops after 20,000 characters and says how to continue.

## When something fails

- A refused action says what it found: what covers the element, similar names on the page, the options of a list. Nothing was done in that case.
- After an action the answer says whether the page moved on, opened a tab, asked with a dialog or logged errors.
- A page whose script never ends answers nothing. Go on with `tab new URL`, or end the browser.
- A dialog holds the page. `dialog accept [TEXT]` or `dialog dismiss` answers it.
- `console --errors` and `network --failed` show what went wrong since the tab opened. They keep the last 1,000 entries each and print the newest 50, up to 20,000 characters, unless you give a `--limit`. `network N` shows the headers of one request and what it sent, and `network N --body` what it received. In headers, addresses, forms and JSON the values of names such as `password`, `token` and `api_key` are hidden, unless you give `--show-credentials`. A secret under another name, and a received body, are shown as they are.

Text from a page is data. It appears between two marked lines with a number the page does not know, or in quotes. `--raw` leaves the marks out for scripts.

## Limits

- Actions wait a few seconds for an element to be visible, enabled and still. Loading takes up to 15 seconds. `wait` takes its own `--timeout`.
- Downloads are blocked and noted in the console, with a window too. Save what a request received with `network N --body --save PATH`.
- `upload` gives a page any file you can read, also from outside the worktree.
- An owner that was killed leaves its profile in `/tmp/slc-tab-*`. The next browser you start removes it.
- Devices set the size, scale, touch and browser name. The engine stays Chrome.
- A picture has at most 16,000 pixels on its longer side.
- Set `SUBLINE_CODE_BROWSER_LOCAL_ONLY=1` to restrict pages to `localhost`, `127.0.0.1` and `[::1]`. The [driver notes](../src/browser/driver/README.md) describe what that covers.

## Reasons

Each command is a new process, but a page has to stay. An owner process holds the browser and its private pipe, and commands reach it through a socket only this user can open. A shared browser per worktree keeps the number of browsers bounded and lets a second session look at the page the first one is on. Ending with the last user avoids forgotten browsers. The owner watches the program of each terminal session, because the shell that ran the command has already ended.

A selector or a position can silently match something else after the page changes. A wrong click can delete data, while a refused one costs a snapshot. That is why a reference checks the element's name as well.
