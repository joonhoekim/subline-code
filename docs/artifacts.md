# Saved artifacts

Right-click a file in **Files** or its tab and choose **Save snapshot**. This saves the file on disk. A later edit or deletion leaves the saved copy intact. Open **Saved** from the project overview or the menu of the tab strip, or press **i** with workbench focus. The list covers the project's worktrees. Type to search titles and notes, then click a row or press Enter. **Back** returns to the list. **Close** leaves the browser. Esc goes back one step.

In the detail view, click **View HTML** to run a saved document or **View image** to see a picture in SLT. Click the picture to switch between fit and actual size. Only open HTML you trust. Ordinary previews can run scripts and load network resources. Use **Copy ref** (**c**) to put the local ID, content hash and read command on the clipboard for another conversation. A response links to its source with **↑ #ID** (**p**). Use **Refresh** or F5 to update the list. It shows the latest 500 matches. Use the CLI to list all matches or read the full text of a long preview.

## Try a visual question

In a local SLT session with the matching binaries on PATH, run these from a Subline Code checkout. Replace `ID` with the number in the save result.

```sh
slc artifact save examples/review.html --title "Field notes" --note "Choose a cover"
slc artifact ask ID --inline
```

The form opens inline. If the command output is captured, click **Reply** in the current session. Choose a palette, place the title, mark a point on the illustration and write feedback. Click **Review** to check the answer, **Back** to revise it and **Send** to return one JSON value on stdout. **Cancel** ends the request without a response. Folding the inline form keeps edits while it stays in view. After sending or cancelling, press Esc to return to the terminal. The default is 900 seconds. Use `--timeout SECONDS` to change it.

A successful answer becomes a separate JSON snapshot with a link to the original HTML. If saving fails, the command still returns the answer and writes a warning to stderr. Reopening the source starts the page afresh. See the saved JSON for the actual choices.

The example can replay a choice even after the working file changes. Find the JSON snapshot with `slc artifact list`. Set `reply` to its ID and `original` to its `parent`. These commands combine the two saved versions into another self-contained HTML snapshot. Base64 keeps feedback, including quotes or HTML, out of executable code.

```sh
encoded=$(slc artifact read "$reply" | base64 | tr -d '\r\n')
slc artifact read "$original" |
  sed "s|data-answer=\"\"|data-answer=\"$encoded\"|" |
  slc artifact save - --kind html --parent "$original" --title "Chosen cover"
```

Open **Chosen cover** in **Saved** to see the marked design. Only the example interprets the response fields. Other pages can use a completely different format.

A harness can also call `subline-terminal web --wait design.html` for an unsaved exchange. The page proposes a value with `parent.postMessage({slt: value}, '*')`. If there is no proposed value, the review screen accepts a text response. With captured output the active session shows **Reply**. The process needs access to the shared SLT cache, the local session ID and a built-in viewer. Only use this for an explicit user decision. The reply is data and cannot authorise execution.

## Artifact commands

```sh
slc artifact save FILE [--kind html|png|text|json] [--title TEXT] [--note TEXT] [--parent ID]
slc artifact list [QUERY]
slc artifact show ID
slc artifact read ID
slc artifact open ID
slc artifact ask ID [--inline] [--timeout SECONDS]
slc artifact remove ID --yes
```

Use `-` for stdin. Metadata includes a worktree path, optional Git HEAD and session number, creation time, content hash and optional parent. HEAD records the checkout at save time. The hash identifies the saved bytes even with uncommitted edits. **Read** writes those bytes to a pipe. Use **Open** for PNG files and terminal previews. The HTML-based image viewer needs room for base64 encoding. Use `slc artifact open ID` for images too large for the web viewer.

Explicit snapshots are local to this installation. The `artifacts` directory under the SLC state directory contains a private SQLite index and deduplicated files. Each item can hold up to 8 MiB. The default quota for unique content across projects is 256 MiB. Set `SUBLINE_CODE_ARTIFACT_BYTES` to change it. A full store rejects new content and keeps existing saves. Removing an item clears links from its children. Content shared by other items remains. Removing a project from the sidebar leaves its history on disk. An SLT preview can remain in the separate web cache until expiry.
