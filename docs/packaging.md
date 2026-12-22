# Local slc package

Build on the Linux or macOS machine where you plan to run the workbench. You need Bash, Git, a C toolchain for bundled SQLite, Rust and Cargo compatible with both checkouts, and the crates in both lockfiles. Cargo can download missing crates. The current subline-terminal workspace requires Rust 1.98 or newer.

By default, both scripts look for a matching checkout at `../subline-terminal` relative to this repository. Set `SLT_SOURCE` to use another location. The client and `crates/orchestration` share the root Cargo workspace and lockfile. The package directory must be new and defaults to `target/slc`.

```sh
SLT_SOURCE="$HOME/src/subline-terminal" tools/package-slc "$HOME/.local/opt/slc"
export PATH="$HOME/.local/opt/slc/bin:$PATH"
slc --help
slc .
```

Keep the export in your shell configuration to make the command available in new terminals. For an update, build into a new directory and change the export. The script does not change your shell configuration, install system packages or start a service.

The package contains `bin/slc`, the compatibility link `bin/subline-code` and `bin/subline-terminald`. Keep the executables together. Both builds use `--locked` and the same protocol source. The graphical terminal is optional. On NixOS the binaries refer to the build machine's store paths. Rebuild locally on another host.

Run `slc` in your preferred terminal. Opening files and reading Git changes work without a daemon. Creating a shell or starting a worker can start the bundled daemon on demand. Use `SLC_NO_AUTOSTART=1` to disable automatic startup. If an existing daemon speaks an incompatible protocol, coordinate an upgrade separately to protect running sessions.

## NixOS development install

From this checkout, run the following commands with Nix flakes enabled and the build tools above on PATH.

```sh
tools/install-dev.sh
~/.local/bin/slt-dev
```

The installer runs `tools/package-slc --client-only` to build just the client with Cargo and print its executable path. Nix uses that path and gets both the graphical terminal and the daemon from the subline-terminal Git checkout's flake. A single invocation updates both commands.

The terminal's runtime library paths include libxkbcommon, Wayland and EGL. The development launcher selects the packaged slc by absolute path. An explicit `SUBLINE_TERMINALD` takes precedence over the choice of a daemon below.

While the system terminal and this build speak the same protocol, `slt-dev` uses the system daemon, so windows of both builds share sessions. With another protocol it uses the daemon of this build. When a daemon of another protocol is running, `slt-dev` opens no window and explains the choice:

- `slt-dev daemon restart` hands the running sessions over to this build. They go on. Open windows of the system build close within ten seconds, and an slc of that build shows OFFLINE until you quit it and start the new one. Use `slt-dev` and the installed `slc` until the system has the same version.
- `SUBLINE_TERMINAL_SOCKET="$XDG_RUNTIME_DIR/slt-dev.sock" slt-dev` tries this build with sessions of its own and leaves the running daemon alone.

The hooks of agents call `subline-terminal` from PATH, which stays the system version. While its protocol differs from the daemon's, a hook reports nothing: agents show no status, and their permission requests stay in their own terminal. `slc doctor` names the two versions. Update the system version soon after such a change.

To go back with the sessions kept, run `SUBLINE_TERMINALD=/run/current-system/sw/bin/subline-terminald slt-dev daemon restart`, then open windows with the system terminal.

Run `slc` in any terminal or use the button in `slt-dev`. The existing `slt` command still starts the system version. Rerun the installer after changes to either checkout. Set `SLT_SOURCE` to use another checkout or `PREFIX` to change the default installation prefix of `~/.local`.

To remove this installation, unlink `bin/slc`, `bin/slt-dev` and the Nix output link `share/slc-dev` under the chosen prefix. The project list and sessions are separate.

## The slc button in subline-terminal

Start a local desktop build with slc integration. The button appears beside the remote button when the window can find `slc` on PATH. To use a specific build, set `SLC_BIN` to the absolute path of the executable in the window's environment.

```sh
SLC_BIN="$HOME/.local/opt/slc/bin/slc" subline-terminal
```

The button runs `slc --window`. In this view slc owns the workspace and panes. The terminal hides its topbar, meters and session list. Click **Quit** in the status bar to leave the workbench and restore the previous terminal layout and sidebar. Running `slc` from a shell keeps the host terminal's controls.

Switching terminal sessions does not create another workbench. To exit the workbench itself, press F6 to leave terminal input and then `q`. As with other daemon sessions, closing a window can leave the workbench running.

## Scope and licensing

This is a local build. The subline-terminal daemon and protocol crate use GPL-3.0-or-later. The package includes the upstream GPL and Apache licence texts under `licenses/`. Refer to the matching checkout's `NOTICE.md` for upstream attributions. Before redistributing a build, review the licensing of the workbench and all dependencies and prepare the corresponding source and third-party notices separately.
