# Using Wormhole: guide for AI agents

> This guide is for agents working in a Roblox project that uses Wormhole. The CLI prints it with `wormhole agents`. If you are changing Wormhole's own code, read CLAUDE.md instead.

Wormhole syncs a Rojo-style project (`default.project.json`) with the place open in Roblox Studio, one command at a time. There is no server to start, no port to choose and nothing to reconnect. Each command finds the open Studio, does one job, prints a short summary and exits with status 0 on success or 1 on failure. Trust the exit status: warnings and notes go to stdout, and stderr only carries errors that made the command fail.

## How to think about it

- **The repo is the source of truth; Studio is where code runs.** Keep them in agreement by running a command whenever they need to match.
- **`wormhole pull` makes Studio match the files. `wormhole push` makes the files match Studio.** Nothing syncs on its own.
- **Neither direction silently throws work away.** `pull` refuses when Studio holds changes that were never pushed, and `push` refuses when it would overwrite files that are newer than Studio's copies. Both list what's at stake.
- **Commands act on the project in the directory you run them from.** Wormhole uses the nearest `default.project.json` above the current directory (or `--project <path>`). After switching branches or worktrees there is nothing to set up; run the next command from there.

## Start here

1. Run `wormhole status`. It prints the place it reached, which project, branch and commit Studio last synced with, which files changed since, any scripts outside the mapped folders, and any local overrides. That tells you whether Studio is running this directory's code.
2. If it fails, read the message (see [Errors](#errors-and-what-to-do)). Most causes need the user: Studio closed, Studio play-testing, plugin missing, or HTTP access denied. Tell the user what's needed instead of retrying in a loop.
3. Run `wormhole map` to see what the project maps to files. It doesn't need Studio.

## Adding Wormhole to a project

When asked to set Wormhole up in a repo:

1. Check `wormhole --version` works. If it doesn't, installing it is a job for the user: they add it with aftman or rokit, run `wormhole plugin install` for the Studio plugin, then restart Studio. Point them to the Install section of Wormhole's README (https://github.com/Stratiz/wormhole#install).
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
2. Run `wormhole pull`. Studio now runs this directory's code, and the output says what it switched from.
3. If the pull refuses because Studio holds changes that were never pushed, those changes belong to the worktree Studio held (the message names it). Push them there first, or rerun with `--discard` if they aren't wanted.

Wormhole keeps track of this per worktree, which is what makes it safe:

- `pull` exports what it's about to replace and refuses if Studio holds changes the worktree it came from doesn't have. This is a real comparison of Studio against the files, not a guess.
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

### Local, uncommitted tweaks (test flags and the like)

When a test worktree needs a change that must never be committed (for example `LocalFlags.freshPlayerDataInStudio = true`, so play-testing doesn't touch real data):

1. `wormhole override src/shared/LocalFlags.luau` copies the file to `.wormhole/overrides/src/shared/LocalFlags.luau`.
2. Edit the copy. `wormhole pull` sends it to Studio instead of the real file and says so.
3. `push` never writes it back to the real file, and `.wormhole/` is git-ignored, so it can't be committed by accident.
4. Delete the copy to stop overriding; the next pull sends the real file again.

`wormhole status` lists active overrides. To keep a Studio edit to an overridden module, copy it into the override; push won't save it.

### Finding where something lives

- `wormhole map src/shared/Util.luau` shows the instance a file becomes.
- `wormhole map ReplicatedStorage/Shared/Util` shows the files behind an instance.
- `wormhole sourcemap -o sourcemap.json` writes a Rojo-compatible sourcemap for luau-lsp.

## Check before you overwrite

Both directions can delete things.

- **`push` mirrors folders.** Inside a pushed folder, files for instances that no longer exist in Studio are deleted. Files Wormhole doesn't recognize (README.md, ignored files) are left alone. Pushing an instance that was deleted in Studio deletes its files.
- **`pull` mirrors too.** Inside folders the project maps with `$path`, Studio instances without a file are destroyed. Containers declared only with `$className` (such as `Workspace`) keep their other children. The whole pull is one undo step, so the user can Ctrl+Z it.

`pull` protects Studio's work on its own. Before changing anything, it exports the folders it is about to replace and compares them with the files of the worktree Studio last synced with. If Studio holds changes that were never pushed (edited, added or deleted scripts, edited models), it refuses and lists them as push would write them (`M`, `A`, `D` and the file). Push those first, or rerun with `--discard` to throw them away. Right after Studio starts it can't check, and says so with a note; `wormhole push --all --dry-run` shows any differences then.

`push` also protects files on its own. Unless you pass `--force`, it refuses, writing nothing, when:

- Studio holds another worktree's content (see [After switching branches](#after-switching-branches-or-worktrees-git-pull-rebasing-or-stashing)).
- Any file it would overwrite or delete changed since Studio last got it, or was never in Studio at all.

When that happens, don't reach for `--force` first:

- If you only meant to save something you changed in Studio, push a narrower target (just that instance) that leaves the listed files out.
- If the files are right and Studio is stale, `wormhole pull`.
- Use `--force` only when Studio's version should replace the files.

Before a broad or risky sync, check what would change:

- `wormhole push --all --dry-run` lists every file that would change, which is also everything in Studio that isn't in the repo. It also warns about files a real push would refuse, and lists scripts outside the mapped folders (which push and pull never see; leftover test scripts in Workspace show up here).
- `wormhole pull --dry-run` lists what a pull would create, update and remove in Studio, and warns if a real pull would refuse.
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
| `wormhole status` | Confirm Studio and the plugin answer, and see what Studio holds |
| `wormhole pull [targets]` | Make Studio match the files (everything, or just the targets; `--discard` throws away unpushed Studio changes) |
| `wormhole push <targets>` / `--all` | Make the files match Studio (`--force` overrides its safety refusals; `--verbose` lists read-only instances it left alone) |
| `wormhole override <file>` | Keep a local, never-committed version of a file for Studio |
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

Reading the output:
- `pull` counts instances (`instances: 0 created, 2 updated, ...`); `push` counts files (`files: 0 added, 0 modified, ...`). The two "unchanged" numbers measure different things.
- `push` sums up data modules (`.json`/`.toml`) whose Studio copy matches the file in one line, and does the same for `.model.json` files and nested projects. It warns individually only when Studio's copy of a data module differs from its file.
- `note: skipped N properties plugins can't set` lists project properties Studio never lets plugins set (such as `Lighting.Technology`). Only `rojo build` applies those. It's expected on every pull. A misspelled property name shows up there too, so check unfamiliar names.

## Errors and what to do

| Message contains | Meaning | Do this |
|---|---|---|
| `no Roblox Studio session answered` | Studio isn't open, is play-testing, lacks the plugin, or was denied HTTP access to localhost | Ask the user to open the place in Edit mode. If the plugin is missing, run `wormhole plugin install` and ask them to restart Studio. |
| `Studio sessions are open` | Several Studio windows answered | Re-run with `--place <placeId or name>` from the list. Ask the user if it's unclear which one. |
| `refusing to push: ... changed since Studio last got them` | Studio's copies of the listed files are older than the files (a checkout or an edit that wasn't pulled), or Studio never had them | Push a narrower target to save only your Studio changes; or `wormhole pull` if the files are right; `--force` only if Studio should win. |
| `refusing to pull: Studio has N change(s) that were never pushed` | Studio holds edits the worktree it came from doesn't have | Push them (from the worktree the message names), or rerun with `--discard` if they aren't wanted. Ask the user if you didn't make them. |
| `Studio holds <path> ..., not this project` | Studio was last synced from another worktree | Run `wormhole pull` here to switch Studio over. |
| `note: nothing has been synced since Studio started` | Studio restarted, so Wormhole doesn't know what it holds and pull couldn't check it for unpushed changes | Run `wormhole push --all --dry-run` if Studio may hold unsaved work, then `wormhole pull`. |
| `has a local override` | Studio's copy of an overridden file differs from the override | Copy the change into the override (`.wormhole/overrides/...`) to keep it; push never writes it. |
| `is not mapped by default.project.json` | Nothing in the project file maps that instance to a folder | Move the instance under a mapped folder, or add a `$path` entry to the project file (ask if unsure). Don't work around it. |
| `Studio's version differs from the .json module ...` (or `.toml`) | Studio's copy of a data module was changed, but push never writes data modules | Make the change in that file, then `pull`. |
| `several siblings share this name` | Two instances in one folder have the same name (ignoring case), so they can't be separate files | Rename one in Studio, then push again. |
| `cannot store ... on disk` | The name can't be a file name (contains `/ \ : * ? " < > \|`, is a reserved Windows name, a script named `init`, ...) | Rename it in Studio, then push again. |
| `speaks protocol` | The plugin and CLI versions don't match | The CLI has installed the matching plugin; ask the user to restart Studio. |
| `Another wormhole command is talking to Studio` | Another command (maybe another agent's) is running | Nothing; this command runs when that one finishes. |
| `port 34880 is used by another program` | Something else is listening on Wormhole's port | Tell the user. |

Warnings printed by `pull` (for example a value that couldn't be converted) don't stop the pull; read them and fix the files they name.

## Several agents at once

Commands from different worktrees queue on Wormhole's single port and run one at a time, so running them in parallel is safe. They do share one Studio place, and the last `pull` wins. Neither command throws away another agent's work silently: `push` won't copy one worktree's Studio content into another's files, and `pull` refuses while Studio holds changes that were never pushed to the worktree they came from. If you hit that refusal for changes you didn't make, ask before using `--discard`. Run `wormhole status` to see whose content Studio holds. For truly parallel testing, have the user open a second Studio window and target it with `--place`; Wormhole then keeps sending that worktree's commands to that window.

## Limits

- Push saves a script's source, Disabled, RunContext, attributes and tags, and a Folder's attributes and tags. Other properties of scripts and Folders aren't saved. Everything else is saved completely as `.rbxm`.
- `.csv` LocalizationTables aren't supported.
- After Studio restarts, the first pull reloads every `.rbxm`-backed instance once.
- Studio's sync history lives in the plugin's memory, so after Studio restarts Wormhole can't tell what it holds, and pull can't check for unpushed changes, until the next pull. Check with `wormhole push --all --dry-run` then.
- When a model file changed on disk since Studio got it, pull can't tell whether Studio also edited that model, so it doesn't count it as unpushed work.
- Each pull first exports the folders it replaces (that's how it finds unpushed work), which adds about the time of a dry-run push. `--discard` skips the check.
