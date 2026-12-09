# werx

A command line tool built with clap and tracing.

```sh
cargo run -- version
cargo run -- help
cargo run -- help version
cargo run -- --verbose version
WERX_LOG=werx=trace cargo run -- version
```

Command results and requested help go to stdout. Logs and CLI errors go to
stderr. Logging defaults to `INFO` for Werx targets and `WARN` for all others.
The global `--verbose` switch sets all targets to `DEBUG`. `WERX_LOG` accepts
tracing-subscriber filter directives and overrides these defaults; an unset or
empty value uses the defaults.

Create a new project with an empty Git-backed Jujutsu repository:

```sh
werx new my-project
```

A project name is required. The command creates `~/work/my-project/default`
and returns without opening a Workplace. Existing destinations are rejected.

Add a project from a Git remote into a Jujutsu workspace:

```sh
werx add git@github.com:torvalds/linux
werx add https://github.com/example/repository.git my-project
WERX_DIR=/tmp/werx-test werx add /path/to/repository
```

Projects default to `~/work`. Set `werx_dir = "~/projects"` in
`~/.config/werx/config.toml` to change it, or use `WERX_DIR` to override it.
Adding projects requires Git on `PATH` for `jj-lib`'s transport. See
[Project model](docs/ProjectModel.md) for the directory layout and terminology.

List projects and workspaces:

```sh
werx project list
werx workspace list
werx workspace list my-project
```

Projects are printed one name per line. Workspaces are printed as
`project/workspace`, sorted by project and workspace name. Without a project
argument, `workspace list` includes every project in the Werx Directory.

Create a workspace based on the current `main` bookmark:

```sh
werx workspace create my-project feature
werx workspace create feature                 # infer the current project
werx workspace create feature --from release
werx start my-project feature                 # create and open its Workplace
werx start feature --from release              # infer project, create, and open
```

Both commands accept `[<project>] <workspace>` and `--from <branch>` (default
`main`). Omitting the project requires running inside a project or one of its
workspace subdirectories. The source must be an existing, unconflicted bookmark. Werx prefers a local
bookmark and falls back to the fetched `origin` bookmark if no local one exists.
It uses the current position without fetching. A new working-copy
commit is created on top of it in `$WERX_DIR/<project>/<workspace>`, sharing the
project's Jujutsu repository. No bookmark or Git branch is created or moved.
Existing destinations and registered workspace names are rejected. An empty
project created with `werx new` needs a `main` bookmark before using the default.
`workspace create` only creates the workspace. `start` then opens that exact
workspace's Workplace using the same activation behavior as `werx on`. If opening
fails, the created workspace remains available.

Open a workspace's persistent Zellij session:

```sh
werx on                    # interactive Workspace picker
werx on linux/df           # match project and workspace separately
werx on feature            # local workspace matches first, then global matches
```

Queries use case-insensitive fuzzy subsequence matching: `df` matches `default`.
With `/`, each segment matches its respective name and ignores the current
project. Empty segments match everything (`linux/`, `/feature`). Without `/`,
results include matching workspace names in the current project, followed by
matches against either project or workspace names across all projects. Results
are deduplicated, ranked by fuzzy score within each group, then sorted by name.
The current project is determined from the working directory, including project
roots, workspace descendants, and metadata directories.

A supplied query with exactly one result opens it directly. Missing, ambiguous,
or zero-result queries open an embedded skim picker; typing searches the full
catalog. Enter opens the selection; Escape or Ctrl-C cancels with exit code 130.
A picker requires an interactive terminal. Queries with multiple `/` characters
and empty catalogs produce errors.

Outside Zellij, `werx on` attaches in the current terminal. Inside Zellij, it
switches the attached client without nesting sessions or terminating the source.
Detaching leaves agents, shells, and other session resources running. Multiple
clients can attach to the same Workplace; simultaneous Werx launches reuse one
session. Failed attachment leaves the created session running. Exited sessions
use Zellij's normal resurrection behavior without forcing saved commands to run.

Werx requires Zellij 0.45.1 or newer on PATH and never installs or bundles it.
To select another executable, set this in `~/.config/werx/config.toml`:

```toml
[zellij]
command = "~/tools/zellij"
```

This setting is one absolute executable path (with optional `~/` expansion),
not a shell command. `WERX_DIR` overrides only the project directory and does not
bypass Zellij configuration. User Zellij configuration, layouts, plugins, and
socket environment are inherited. Workplaces appear in the normal Zellij session
manager; Inbox and Attention operate normally on Zellij versions supporting them.

Session names are `w-<project>` for the `default` workspace and `w-<workspace>`
for named workspaces. If the name is already in use, Werx adds the first available
counter (`-1`, `-2`, and so on), including for default workspaces. Running and
exited sessions both reserve their names. Assigned names remain stable across
reattachment and resurrection, even if a shorter name becomes available.

Werx records workspace-to-session associations and serializes allocation under
`$XDG_STATE_HOME/werx/` (default `~/.local/state/werx/`), shared across projects and
Werx directories. Unrelated sessions are never adopted or killed. Old
`werx-<project>-<workspace>-<path-hash>` sessions and project-local ownership records
are ignored; remove those sessions manually when no longer needed. External
renames and workspace moves currently release the association; a later launch can
create a replacement.
Werx never terminates sessions on detach or activation failure. Explicit Zellij
termination, final-pane closure, crashes, and machine shutdown can still end them.

Development setup and verification:

```sh
mise install
mise exec -- just validate
mise exec -- just test
```

Install [just](https://just.systems/) to run these recipes. `just` defaults to
`validate`, which runs formatting, lint, and compile checks. The individual
recipes are `fmt`, `lint`, and `check`.

Install a release build from this checkout with `just install` (or
`mise exec -- just install`). This replaces `~/.local/bin/werx` with the local
build. Add `~/.local/bin` to your `PATH` yourself to use it as your global
`werx` command.

`mise.toml` pins Zellij 0.45.1. End-to-end tests use the real `zellij` already on
PATH and fail if it is missing. They drive interactive clients with a PTY and
use separate temporary configuration, cache, and socket directories. Cleanup
only deletes sessions in each test's own namespace. No Zellij mocks are used.

Manage configuration:

```sh
werx config list
werx config list --project my-project
werx config set zellij.command /usr/local/bin/zellij
werx config set zellij.command /opt/bin/zellij --project my-project
werx config set zellij.command /usr/local/bin/zellij --directory
werx config set werx_dir '~/projects' --global
werx config remove zellij.command
```

Settings load from `~/.config/werx/config.toml`, then
`$WERX_DIR/werx.toml`, then `$WERX_DIR/<project>/.werx.toml`, with later
values overriding earlier values. The current directory identifies the project,
including when running from a workspace subdirectory. Outside a project, only
user and directory settings apply; `--project NAME` selects a project explicitly.
`list` prints each effective setting and its source file, environment variable,
or built-in default.

`set` and `remove` default to the current project. Use `--global`, `--directory`,
or `--project [NAME]` to select the scope. Removing a setting exposes the value
from the next layer. Values accept TOML literals or unquoted strings. Edits
rewrite the selected TOML file and preserve other settings, but remove comments
and normalize formatting. `werx_dir` is configured globally: it selects the
files to load, and `WERX_DIR` takes precedence over it. It cannot be set in
lower scopes through this command.
