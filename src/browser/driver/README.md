# Managed Chrome

The owner process launches Chrome or Chromium with a fresh private profile. Set
`SUBLINE_CODE_BROWSER` to an absolute executable path to select a build. The
browser must support its normal sandbox and the DevTools pipe on file
descriptors 3 and 4. It opens no debugging port.

The driver attaches to every tab before its page runs, so the console and the
list of requests start at the beginning. Commands act on the current tab. When
it closes, they fail until another one is chosen, because a different page must
never receive input meant for this one. The owner closes the browser and removes
the profile when it drops the driver.

Actions check the top-level HTTP(S) URL. Local and remote hosts work by
default. With `SUBLINE_CODE_BROWSER_LOCAL_ONLY=1`, the driver checks for
`localhost`, `127.0.0.1` or `[::1]` before navigation and at each action. The
checks restrict driver actions and do not filter the browser's network traffic.
Page scripts can observe form data, load external resources and navigate away.

## Finding an element

A snapshot numbers the elements that can be used. A number belongs to one node of
one document and is never given out again. Before an action the driver checks that
the document is the same, that the node is still on the page and that its role and
name are the ones the snapshot showed. Lists reuse a node for another row, so the
node alone is not enough.

A selector takes the first match in the page, including open shadow roots, and
then in its frames. Frames of another site run in another process with a DevTools
session of their own. Points are carried through each frame element to the page.

## Input

Clicks, keys, wheel and drags are browser input events, which pages trust. Before a
click the element must be visible, enabled, still, and on top at the point used.
The driver also watches the press inside the page and holds it back when it would
land on something else, because a page can move between the check and the press.

Setting a `<select>`, a date, a colour or a range has no such event. The driver sets
the value and dispatches `input` and `change`. Text typed into a field causes its
`change` event when the field loses the focus.

`page.js` runs in an isolated world. The page cannot see it or replace the DOM
functions it uses. Selectors and text are passed as values, never as source.
