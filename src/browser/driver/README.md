# Managed Chrome tab

The broker launches Chrome or Chromium with a fresh private profile. Set
`SUBLINE_CODE_BROWSER` to an absolute executable path to select a build.
For isolated tests, set `SUBLINE_CODE_BROWSER_HEADLESS=1`. The browser must
support its normal sandbox and the DevTools pipe on file descriptors 3 and 4.

The driver creates one target and attaches to its ID. Closing the tab ends
access even if another tab has the same URL. The broker closes its private
browser and removes the profile when it drops the driver.

Actions check the top-level HTTP(S) URL. Local and remote hosts work by
default. With `SUBLINE_CODE_BROWSER_LOCAL_ONLY=1`, the driver checks for
`localhost`, `127.0.0.1` or `[::1]` before navigation and at each action.
A selector addresses the
first matching element in that document. Fill sets an input or textarea value
and dispatches input and change events. Click calls the element's DOM click
method. Pages that require trusted physical input may ignore these events.
Screenshots capture the visible viewport as PNG.

Page scripts can observe form data, load external
resources and navigate away. The URL checks restrict driver actions and do
not filter the browser's network traffic.
