# Using Wormhole: guide for AI agents

> This guide is for agents working in a Roblox project that uses Wormhole. The CLI prints it with `wormhole agents`. If you are changing Wormhole's own code, read CLAUDE.md instead.

Wormhole syncs a Rojo-style project (`default.project.json`) with the place open in Roblox Studio, one command at a time. There is no server to start, no port to choose and nothing to reconnect. Each command finds the open Studio, does one job, prints a short summary and exits with status 0 on success or 1 on failure.

## How to think about it

- **The repo is the source of truth; Studio is where code runs.** Keep them in agreement by running a command whenever they need to match.
- **`wormhole pull` makes Studio match the files. `wormhole push` makes the files match Studio.** Nothing syncs on its own.
- **Commands act on the project in the directory you run them from.** Wormhole uses the nearest `default.project.json` above the current directory (or `--project <path>`). After switching branches or worktrees there is nothing to set up; run the next command from there.

## Start here

1. Run `wormhole status`. It prints the place it reached, which project, branch and commit Studio last synced with, and which files changed since. That tells you whether Studio is running this directory's code.
2. If it fails, read the message (see [Errors](#errors-and-what-to-do)). Most causes need the user: Studio closed, Studio play-testing, plugin missing, or HTTP access denied. Tell the user what's needed instead of retrying in a loop.
3. Run `wormhole map` to see what the project maps to files. It doesn't need Studio.

## Adding Wormhole to a project

When asked to set Wormhole up in a repo:

1. Check `wormhole --version` works. If it doesn't, installing it is a job for the user: they run `lune run install` from a Wormhole checkout, which also installs the Studio plugin, then restart Studio. Point them to Wormhole's README.
2. Check the repo has a `default.project.json` whose tree starts with `"$className": "DataModel"`. Rojo projects work unchanged; Rojo-only fields such as `servePort` are ignored. Run `wormhole map` and confirm the mappings match the source folders. If there is no project file, propose one to the user rather than inventing a layout.
3. Add the snippet below to the repo's agent instructions: `CLAUDE.md` for Claude Code, `AGENTS.md` for other agents. Create the file if it doesn't exist.
4. With the place open in Studio, run `wormhole status`, then the checks in [Check before you overwrite](#check-before-you-overwrite). Report any differences between Studio and the repo, and let the user decide which side wins before the first `pull` or `push`.

Don't add other files: Wormhole needs no config, and branches and worktrees need no setup.

The snippet:

```md
## Roblox Studio sync

This project syncs with Roblox Studio through Wormhole (the `wormhole` CLI). Before syncing, testing in Studio or saving changes made in Studio, run `wormhole agents` and follow that guide. In short: edit files, then `wormhole pull`; after changing anything in Studio, `wormhole push <instance path>` and review `git diff`.
```

## Workflows

### Changing code (the default)

1. Edit the files in the repo.
2. Run `wormhole pull`, or `wormhole pull <file or folder>` to sync just what you touched.
3. Check the change in Studio with `wormhole exec` (below), a Studio MCP tool, or by asking the user to play-test.

### After switching branches or worktrees, `git pull`, rebasing or stashing

There is no server to restart or reconnect. Studio holds whatever was last pulled, so:

1. Run `wormhole status` from the directory you're working in. It says whether Studio holds this worktree, and lists files that changed since Studio last got them.
2. If Studio holds anything you made there that isn't in a file yet, push it first, to the worktree it belongs to.
3. Run `wormhole pull`. Studio now runs this directory's code, and the output says what it switched from.

Wormhole keeps track of this per worktree, which is what makes it safe:

- `push` refuses when Studio holds another worktree's content, because pushing would copy that worktree's code over this one's files.
- `push` refuses to overwrite or delete files that changed since Studio last got them (after a checkout, or an edit you didn't pull), because Studio's copies are older. It lists the files.
- `exec` warns when Studio isn't running this directory's current code.

### Something was changed in Studio

This covers edits made through Studio MCP tools, by `wormhole exec`, or by the user. Save them to the repo straight away:

1. `wormhole push <instance path>`, for example `wormhole push ServerScriptService/Combat`.
2. `git diff` (and `git status` for new files) to review what was written.

### Building non-script content (parts, models, UI, effects)

Build it in Studio (through Studio MCP tools or `wormhole exec`), then `wormhole push` it. Instances that aren't scripts, Folders or StringValues are saved as `.rbxm` files that Studio itself wrote. Never write or edit `.rbxm`/`.rbxmx` files by hand.

### Running code and tests in Studio

- `wormhole exec "return #workspace:GetDescendants()"` runs Luau and prints what it printed and returned.
- `wormhole exec tests/run.luau` runs a file from the repo. `-` reads the code from stdin.
- Prints from required modules and spawned threads are captured. Warnings are prefixed `warning:` and errors `error:`. Returned values appear as `-> value`.
- The exit status is 1 if the code fails to compile, throws or outlives `--timeout` (default 120 s, after which it is stopped). Error messages and stack traces go to stderr.
- The code runs in Edit mode with plugin permissions. Whatever it changes in the place is one undo step, but it is not saved to the repo. Push anything you mean to keep, and make script changes in files rather than through `exec`.
- For code that has to run during a play-test, use a Studio MCP tool; `exec` only reaches Edit mode.
- If `exec` prints `note: ... changed since Studio last got them` or `note: Studio holds ...`, the results came from older or different code. Run `wormhole pull` and run it again.

### Finding where something lives

- `wormhole map src/shared/Util.luau` shows the instance a file becomes.
- `wormhole map ReplicatedStorage/Shared/Util` shows the files behind an instance.
- `wormhole sourcemap -o sourcemap.json` writes a Rojo-compatible sourcemap for luau-lsp.

## Check before you overwrite

Both directions can delete things.

- **`push` mirrors folders.** Inside a pushed folder, files for instances that no longer exist in Studio are deleted. Files Wormhole doesn't recognize (README.md, ignored files) are left alone. Pushing an instance that was deleted in Studio deletes its files.
- **`pull` mirrors too.** Inside folders the project maps with `$path`, Studio instances without a file are destroyed. Containers declared only with `$className` (such as `Workspace`) keep their other children. The whole pull is one undo step, so the user can Ctrl+Z it.

`push` also protects files on its own. Unless you pass `--force`, it refuses, writing nothing, when:

- Studio holds another worktree's content (see [After switching branches](#after-switching-branches-or-worktrees-git-pull-rebasing-or-stashing)).
- Any file it would overwrite or delete changed since Studio last got it, or was never in Studio at all.

When that happens, don't reach for `--force` first:

- If you only meant to save something you changed in Studio, push a narrower target (just that instance) that leaves the listed files out.
- If the files are right and Studio is stale, `wormhole pull`.
- Use `--force` only when Studio's version should replace the files.

Before a broad or risky sync, check what would change:

- `wormhole push --all --dry-run` lists every file that would change, which is also everything in Studio that isn't in the repo. It also warns about files a real push would refuse. Run it before a full `pull` when Studio may hold unsaved work; if it lists changes you didn't make, ask the user before pulling over them.
- `wormhole pull --dry-run` lists what a pull would create, update and remove in Studio.
- Push the narrowest target that covers your change. Prefer `wormhole push ReplicatedStorage/Shared/Inventory` over `wormhole push --all`.
- After any push, check `git status` and `git diff`.

## Targets

`pull`, `push` and `map` accept either kind of target:

- **Instance paths:** `ReplicatedStorage/Shared/Util`. Slash-separated names may contain dots. `game.ReplicatedStorage.Shared.Util` also works when no name contains a dot.
- **Repo paths:** `src/shared/Util.luau`, or a folder.

`push` also accepts instances that have no files yet, as long as an ancestor folder is mapped. Wormhole creates the files, choosing names the way Rojo does.

## Commands

| Command | Use it to |
|---|---|
| `wormhole status` | Confirm Studio and the plugin answer |
| `wormhole pull [targets]` | Make Studio match the files (everything, or just the targets) |
| `wormhole push <targets>` / `--all` | Make the files match Studio (`--force` overrides its safety refusals) |
| `wormhole exec <code \| file \| ->` | Run Luau in Studio; print its output and return values |
| `wormhole map [paths]` | Show file ↔ instance mappings (no Studio needed) |
| `wormhole sourcemap -o sourcemap.json` | Write a sourcemap for luau-lsp (no Studio needed) |
| `wormhole plugin install` | Install the plugin that matches this CLI (the user then restarts Studio) |

Useful flags:
- `--dry-run` previews `pull` and `push`.
- `--json` gives machine-readable output for `status`, `pull`, `push`, `exec` and `map`.
- `--place <placeId or place name>` picks a Studio window when several are open.
- `--wait <s>` sets how long to wait for Studio to answer (default 15).
- `--timeout <s>` sets how long Studio may work (default 120).

## Errors and what to do

| Message contains | Meaning | Do this |
|---|---|---|
| `no Roblox Studio session answered` | Studio isn't open, is play-testing, lacks the plugin, or was denied HTTP access to localhost | Ask the user to open the place in Edit mode. If the plugin is missing, run `wormhole plugin install` and ask them to restart Studio. |
| `Studio sessions are open` | Several Studio windows answered | Re-run with `--place <placeId or name>` from the list. Ask the user if it's unclear which one. |
| `refusing to push: ... changed since Studio last got them` | Studio's copies of the listed files are older than the files (a checkout or an edit that wasn't pulled), or Studio never had them | Push a narrower target to save only your Studio changes; or `wormhole pull` if the files are right; `--force` only if Studio should win. |
| `Studio holds <path> ..., not this project` | Studio was last synced from another worktree | Run `wormhole pull` here to switch Studio over (after pushing anything unsaved to the worktree it belongs to). |
| `note: nothing has been synced since Studio started` | Studio restarted, so Wormhole doesn't know what it holds | Run `wormhole pull` before trusting results. |
| `is not mapped by default.project.json` | Nothing in the project file maps that instance to a folder | Move the instance under a mapped folder, or add a `$path` entry to the project file (ask if unsure). Don't work around it. |
| `not written, it is defined by the ...` | The instance comes from a `.model.json`, `.json`, `.toml` file or a nested package project, which push never rewrites | Edit that file directly, then `pull`. |
| `several siblings share this name` | Two instances in one folder have the same name (ignoring case), so they can't be separate files | Rename one in Studio, then push again. |
| `cannot store ... on disk` | The name can't be a file name (contains `/ \ : * ? " < > \|`, is a reserved Windows name, a script named `init`, ...) | Rename it in Studio, then push again. |
| `speaks protocol` | The plugin and CLI versions don't match | The CLI has installed the matching plugin; ask the user to restart Studio. |
| `Another wormhole command is talking to Studio` | Another command (maybe another agent's) is running | Nothing; this command runs when that one finishes. |
| `port 34880 is used by another program` | Something else is listening on Wormhole's port | Tell the user. |

Warnings printed by `pull` (for example a property that couldn't be set) don't stop the pull; read them and fix the files they name.

## Several agents at once

Commands from different worktrees queue on Wormhole's single port and run one at a time, so running them in parallel is safe. They do share one Studio place, and the last `pull` wins. `push` won't copy one worktree's Studio content into another's files, but `pull` still replaces whatever Studio holds, including another agent's unpushed work. Run `wormhole status` to see whose content Studio holds, and coordinate before pulling over it. For truly parallel testing, have the user open a second Studio window and target it with `--place`; Wormhole then keeps sending that worktree's commands to that window.

## Limits

- Push saves a script's source, Disabled, RunContext, attributes and tags, and a Folder's attributes and tags. Other properties of scripts and Folders aren't saved. Everything else is saved completely as `.rbxm`.
- `.csv` LocalizationTables aren't supported.
- After Studio restarts, the first pull reloads every `.rbxm`-backed instance once.
- Studio's sync history lives in the plugin's memory, so after Studio restarts Wormhole can't tell what it holds until the next `pull`.
- `pull` can't tell whether Studio holds changes that were never pushed. Check with `wormhole push --all --dry-run` when in doubt.
