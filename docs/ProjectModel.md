# Project model

The Werx Directory contains all managed projects. Its default location is
`~/work`. `WERX_DIR` overrides `werx_dir` in `~/.config/werx/config.toml`, which
overrides the default. Paths support `~` for the home directory; relative paths
are resolved against the current directory.

```text
~/work/
  werx.toml
  <project>/
    .werx.toml
    .werx/
    default/
    <workspace>/
```

- `werx.toml` marks a Werx Directory. It has no settings currently.
- A Project represents one repository. Its directory is the Project Root.
- `.werx.toml` marks a Project Root and holds project configuration. It has no
  settings currently.
- `.werx/` holds project metadata.
- `default/` is the default Jujutsu Workspace and owns the project's main
  repository. It is created when the project is added or created and must remain
  in place.
- Each additional `<workspace>/` is a named Jujutsu Workspace sharing the
  project's repository.
- A Workplace is a Zellij session focused on one Workspace. Each Workspace has
  zero or one Workplace. Adding or creating a project does not start a Workplace.

Werx interacts with repositories through `jj-lib`. Workspace and Workplace are
separate project elements; further elements can be added to the model.

`werx new <name>` creates a Project Root with an empty Git-backed Jujutsu
repository in `default/` and returns. The name is required. The repository has
no remotes or bookmarks.

`werx add <git-url> [<name>]` creates a Project Root, fetches the repository into
`default/`, and creates a working-copy commit above the remote's default branch.
The remote is named `origin`, and its default branch is tracked as a local
bookmark. A remote without a default branch is rejected.
The default project name is the URL's final path segment, with a trailing `.git`
removed. Names must be single non-hidden directory names; `werx.toml` is reserved.
Existing destinations are rejected. A failed add or new removes its incomplete
Project Root. The Werx Directory and its marker remain.

`werx project list` lists immediate subdirectories containing `.werx.toml`.
`werx workspace list [<project>]` lists the workspaces recorded by Jujutsu in
one project or all projects. Unrelated subdirectories are excluded. Projects
are printed as names; workspaces are printed as `project/workspace`. Both lists
are sorted by name. An absent Werx Directory produces an empty list. Existing
Werx Directories require `werx.toml`; invalid markers, unknown requested projects,
and unreadable repositories produce errors.

## Workplaces

A Workplace is an ordinary Zellij session associated with a Workspace. The
association is resolved live, with explicit absent, running, and exited states;
a Workspace does not cache a potentially stale session association. The
`WorkplaceManager` exposes lookup, ensure-running, and activation operations for
reuse by future commands. `ZellijClient` owns command execution, capabilities,
and session discovery. `WorkspaceQuery` and `QueryContext` implement resolution
independently of the CLI picker and Zellij.

`WerxDirectory::workspaces` discovers registered Jujutsu workspaces as model
objects. Before opening a Workplace, Werx validates the working directory,
Jujutsu workspace name, and shared project repository. Each Workspace must be a
direct child of its Project Root.

Werx names default Workplaces `w-<project>` and named Workplaces `w-<workspace>`.
If that name conflicts with any running or exited Zellij session, it tries
`-1`, `-2`, and so on until a name is available. The assigned name is retained
while its session exists, including across resurrection.

Ownership records map canonical Workspace paths to session names in
`$XDG_STATE_HOME/werx/workplaces.toml` (default
`~/.local/state/werx/workplaces.toml`). A user-wide advisory lock serializes
allocation across projects and Werx directories; locking ends before attachment.
Records are written atomically before creation, allowing a later invocation to
recover from an interrupted launch. Reassigning a deleted session's name replaces
its old ownership record, so the former Workspace cannot adopt the new session.
Legacy long names and project-local ownership records are ignored.

`werx on [query]` selects a Workspace with the shared query engine and embedded
skim picker, ensures its session runs, then attaches or switches the calling
Zellij client. Creation uses the Workspace Root as the subprocess working
directory. Existing sessions retain their pane layout and working directories.
Exited sessions use Zellij's normal resurrection support.

These are normal sessions in the user's Zellij namespace, accessible through
Zellij commands and UI. No private socket namespace, custom plugin, layout, or
attention service is installed. Zellij's Inbox aggregates their pane attention
normally on versions supporting it. Agents and shells report status through
Zellij's existing integrations.

Detach and failed activation leave the session running. Werx adds no automatic
termination or pruning. External renames and Workspace moves are not tracked in
this version; they release the association. Explicit Zellij
termination, final-pane closure, crashes, or shutdown can also end a session.
Deletion, pruning, agent policies, and transparent rename tracking are future
work.
