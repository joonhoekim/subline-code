# Local TCP listeners

Run `slc ports` to see listening TCP ports grouped by live local terminal session.
Use a session name, an ID such as `'#42'`, or `.` for the current session.
A plain number also works as an ID when no session has that name.

```sh
slc ports
slc ports dev
slc ports --json '#42'
```

Each JSON row in the array has `id`, `name` and `ports`. The ports are sorted
and unique. `[]` means no listeners were found. `null` means discovery was
unavailable. A remote target or unsupported platform returns an error.
For another machine's sessions use `subline-terminal remote HOST --ports`, and
`--forward PORT` to open one of them on this machine.

The workbench checks approximately every three seconds in the background.
It waits longer between scans on a busy machine or a large process tree.
Look in **Agents**, the worktree overview or a terminal pane heading.
An ellipsis indicates more ports than fit. Use the CLI for a fresh, full list.

On Linux, slc matches socket descriptors in the session program and its
descendants to listening entries in the local network namespace's
`/proc/net/tcp` and `tcp6` tables. On macOS it uses process metadata and
the system `lsof` with numeric addresses and ports. Permissions, processes
exiting during a scan and detached processes outside the tree can limit
the result. The daemon's PID, process parentage and start times help reject
stale results. Saved session identities include the boot ID.

A port number alone cannot identify a service or show whether it is reachable.
Discovery sends no traffic to listeners and opens no links.
