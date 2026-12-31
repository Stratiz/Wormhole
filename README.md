# Wormhole

Wormhole moves code and assets between a Rojo-style project on disk and the place open in Roblox Studio, one command at a time. It replaces Rojo's live sync with explicit commands that an agent (or you) runs when needed:

```sh
wormhole pull                          # files -> Studio
wormhole push ServerScriptService/Main # Studio -> files
wormhole push --all                    # everything the project maps, Studio -> files
```

It reads the same `default.project.json` files as Rojo, so existing projects work unchanged.

## Why

Rojo keeps a server running and syncs continuously. In practice that means server crashes, a port per project and per branch, and reconnecting by hand every time a branch or worktree changes. Agents working in parallel worktrees make all of that worse.

Wormhole has no server to keep alive:

- **Nothing runs in the background.** Each command starts, does one job and exits. A crashed or stale server can't happen.
- **One fixed port.** The plugin always polls `localhost:34880`. Each command answers from the directory it was run in, so switching branches or worktrees needs no reconnecting: run the command from the new directory.
- **No UI.** The plugin has no toolbar or widgets. Everything is a CLI command with readable output, a `--json` mode and a non-zero exit code on failure, which is what agents need.
- **Explicit direction.** `pull` makes Studio match the files and `push` makes the files match Studio. Nothing syncs behind your back.

## How it works

```
 wormhole pull / push / status                     Roblox Studio
 ─────────────────────────────                     ─────────────────────────────
 1. reads default.project.json
    and the files it maps
 2. listens on 127.0.0.1:34880   <── poll ──────   Wormhole plugin polls every second
 3. answers with the command     ── command ──>    4. applies it (pull) or serializes
                                                      instances (push)
 6. writes files / prints the    <── result ────   5. reports back
    summary, then exits
```

When no command is running nothing listens on the port, so the plugin's polls fail instantly and silently. When several commands run at once (several agents), they queue for the port and run one after another.

### Switching branches and worktrees

There's nothing to restart. Studio holds whatever was last pulled, and every command reads the files in the directory it runs from, so switching is `wormhole pull` from the new branch or worktree.

Wormhole remembers which project, branch and commit Studio was last synced with (the plugin reports it with every poll). Each worktree also has a record of what its files looked like when Studio last got them, kept in that worktree's `.git` directory and never in your files. With those two:

- `wormhole status` says what Studio holds and which files changed since.
- `wormhole pull` says when it switched Studio to another branch or worktree.
- `wormhole push` refuses, writing nothing, when Studio holds another worktree's content, or when a file it would overwrite or delete changed since Studio last got it (for example after a `git checkout` without a pull). `--force` overrides both.
- `wormhole exec` warns when Studio isn't running the current directory's code.

Scripts travel as plain source. Everything else (Parts, Models, GUIs, ...) travels as `.rbxm` made by Studio's own [`SerializationService`](https://create.roblox.com/docs/reference/engine/classes/SerializationService), so any instance Studio can save, Wormhole can save.

## Install

With [aftman](https://github.com/LPGhatguy/aftman) or [rokit](https://github.com/rojo-rbx/rokit), add Wormhole to `aftman.toml` or `rokit.toml` in your game repo:

```toml
[tools]
wormhole = "stratiz/wormhole@0.1.0"
```

Then install the CLI (`aftman install` or `rokit install`), and the Studio plugin that comes with it:

```sh
wormhole plugin install
```

Restart Studio afterwards. The first time the plugin polls, Studio may ask whether Wormhole can connect to localhost: allow it. The plugin goes in Studio's plugins folder (`%LOCALAPPDATA%\Roblox\Plugins` on Windows, `~/Documents/Roblox/Plugins` on macOS).

You can also download the CLI for Windows, macOS or Linux from [Releases](https://github.com/Stratiz/wormhole/releases) and put it on your PATH.

**After updating**, run `wormhole plugin install` again and restart Studio: the plugin version must match the CLI.

### From source

You need [Rust](https://rustup.rs) and [Lune](https://lune-org.github.io/docs).

```sh
git clone https://github.com/stratiz/wormhole
cd wormhole
lune run install
```

That builds and installs both the CLI and the plugin. Without Lune: `cargo install --path . --locked`, then `wormhole plugin install`.

## Adding Wormhole to a project

[Install Wormhole](#install) first. Then, in each game repo:

1. **Check the project file.** Wormhole reads the repo's `default.project.json`. An existing Rojo project works as is, as long as its tree starts with `"$className": "DataModel"`; Rojo-only fields like `servePort` are ignored. If the repo has no project file yet, a minimal one looks like this:

   ```json
   {
     "name": "MyGame",
     "tree": {
       "$className": "DataModel",
       "ReplicatedStorage": { "Shared": { "$path": "src/shared" } },
       "ServerScriptService": { "Server": { "$path": "src/server" } },
       "StarterPlayer": {
         "StarterPlayerScripts": { "Client": { "$path": "src/client" } }
       }
     }
   }
   ```

   Run `wormhole map` to confirm it maps the folders you expect.

2. **Connect.** Open the place in Studio and run `wormhole status` from the repo.

3. **Do the first sync carefully.** If the place and the repo may have drifted apart, look before overwriting either side. `wormhole push --all --dry-run` lists what's in Studio but not in the files, and `wormhole pull --dry-run` lists what a pull would change in Studio. Push anything from Studio worth keeping, then `wormhole pull`, and commit.

4. **Tell your agents.** Add this to the repo's `CLAUDE.md` (Claude Code) or `AGENTS.md` (other agents):

   ```md
   ## Roblox Studio sync

   This project syncs with Roblox Studio through Wormhole (the `wormhole` CLI). Before syncing, testing in Studio or saving changes made in Studio, run `wormhole agents` and follow that guide. In short: edit files, then `wormhole pull`; after changing anything in Studio, `wormhole push <instance path>` and review `git diff`.
   ```

   `wormhole agents` prints [AGENTS.md](AGENTS.md), the full guide, from whichever Wormhole version is installed, so the repo never holds an outdated copy.

5. **Optional: pin the place.** Add `"servePlaceIds": [1234567890]` (the published place's id) to the project file, and commands will only talk to that place even when several Studio windows are open. Unpublished places have no id, so leave this out if you work in local files.

That's all. Wormhole needs no config of its own, and branches and worktrees need no setup.

**Coming from Rojo:** stop running `rojo serve` and disconnect the Rojo plugin; it can stay installed, and Rojo stays useful for `rojo build`. For luau-lsp, `wormhole sourcemap -o sourcemap.json` writes the same sourcemap format. It has no watch mode, so rerun it after adding or moving files, or keep using `rojo sourcemap --watch`.

## Commands

All commands find the nearest `default.project.json` above the current directory, or take `--project <file or dir>`.

### `wormhole pull [TARGET...]`

Makes Studio match the files. With no targets, pulls the whole project. Targets can be repo paths (`src/shared/Util.luau`) or instance paths (`ReplicatedStorage/Shared/Util`).

- Instances are matched by name, updated in place and recreated only if their class changed.
- Inside folders the project maps with `$path`, Studio children that have no file are removed (Rojo's default). Containers declared only with `$className` (like `Workspace`) keep their other children. Terrain and Camera are never removed.
- `.rbxm` models are only reloaded when their file changed since Wormhole last loaded or saved them. The first pull after Studio restarts reloads them all once.
- The whole pull is one undo step in Studio.
- **Pull never silently throws away Studio work.** Before changing anything, it exports the folders it's about to replace (the same as a dry-run push) and compares them with the files of the worktree Studio last synced with. If Studio holds changes that were never pushed, it refuses and lists them. `--discard` pulls anyway. This compares Studio's actual contents with the files, so it doesn't depend on catching events while the edits happened. It adds about the time of a dry-run push, and it can't run until something has been synced since Studio started (the pull says so).
- Properties Studio never lets plugins set (`Lighting.Technology`, `Workspace.PhysicsSteppingMethod`, ...) are listed in one note per pull rather than as warnings. Only `rojo build` applies them.
- Counts are instances: `instances: 0 created, 2 updated, 0 removed, 7514 unchanged`.
- `--dry-run` reports what would change without touching Studio, including whether a real pull would refuse.

### `wormhole push [TARGET...] [--all]`

Writes Studio's version of the targets to disk. Targets can be instance paths or repo paths. `--all` pushes everything the project maps to files.

- Edits go back to the file that already defines the instance, keeping its extension and line endings.
- New instances get new files named the Rojo way. A module that gains children becomes a folder with `init.luau`. Instances that are not scripts, Folders or childless StringValues are saved as `.rbxm`.
- Within a pushed folder the files mirror Studio: files for instances deleted in Studio are removed. Files Wormhole doesn't recognize (`README.md`, ignored files) are never touched.
- Pushing an instance that was deleted in Studio deletes its files.
- Script `Disabled`, a `RunContext` the file suffix can't express, attributes and tags are written to `.meta.json`, keeping any other keys already there.
- Pushing something the project doesn't map is an error that says which project entry is missing.
- Push refuses, writing nothing, when Studio holds another worktree's content, or when a file it would overwrite or delete changed on disk since Studio last got it, so Studio's copy is older. Push a narrower target, `pull` first, or pass `--force` if Studio's version should win.
- Push never writes `.json`/`.toml` data modules, `.model.json` files or nested projects. When Studio's copy of a data module matches its file it's counted in one summary line (`--verbose` lists them); when it differs, push warns about that file.
- Counts are files: `files: 0 added, 0 modified, 0 deleted, 6254 unchanged`.
- `--dry-run` lists the file changes without writing, plus scripts that live outside every mapped folder (push and pull never see those).

### `wormhole exec <CODE | FILE | ->`

Runs Luau in the open place and prints what it printed and returned. CODE can be source text, a path to a `.luau`/`.lua` file, or `-` to read stdin.

```sh
wormhole exec "return #workspace:GetDescendants()"
wormhole exec scripts/check-assets.luau
```

- Everything printed while the code runs is captured, including prints from modules it requires and threads it starts. Warnings are prefixed `warning:` and errors `error:`.
- Returned values are printed as `-> value` (instances by full name, tables as JSON).
- Exits with status 1 when the code doesn't compile, throws (the message and stack trace go to stderr) or is still running at `--timeout`, in which case it is stopped.
- Changes the code makes to the place are one undo step.
- The code runs in Edit mode with the plugin's permissions, so it can do anything a plugin can. That's no more access than any program on your machine already has, since such a program could also write to Studio's plugins folder.

### `wormhole override <FILE>`

Keeps a local, never-committed version of a file for Studio. It copies FILE to `.wormhole/overrides/<same path>`; edit the copy. `pull` sends the copy to Studio instead of the file and says so, `push` never writes it back, and `status` lists active overrides. `.wormhole/` holds a `.gitignore` of `*`, so nothing in it can be committed by accident. Delete the copy to stop overriding.

Typical use: a test worktree that always needs `LocalFlags.freshPlayerDataInStudio = true` so play-testing never touches real player data.

### Other commands

| Command | What it does |
|---|---|
| `wormhole status` | Checks that Studio and the plugin answer; prints the place, what Studio holds, files changed since, scripts outside the mapped folders and local overrides. |
| `wormhole map [PATH...]` | Shows which files back which instances. No Studio needed. |
| `wormhole sourcemap [-o sourcemap.json]` | Writes a Rojo-compatible sourcemap for luau-lsp. |
| `wormhole agents` | Prints the guide for AI agents ([AGENTS.md](AGENTS.md)). |
| `wormhole plugin install [--dir DIR]` | Installs the matching plugin into Studio's plugins folder. |
| `wormhole plugin build -o FILE` | Writes the plugin model to a file. |

### Several Studio windows

If more than one Studio window is open, a command refuses to guess and lists them. Pick one with `--place <placeId | place name | session id>` (or `WORMHOLE_PLACE`), or list the project's places in `servePlaceIds` in the project file. Once a command reaches a Studio window, later commands from the same project go to that window directly.

### Options for commands that talk to Studio

| Option | Default | |
|---|---|---|
| `--wait <seconds>` | 15 | How long to wait for Studio to check in |
| `--timeout <seconds>` | 120 | How long Studio may take to run the command |
| `--place <id or name>` | | Which Studio window to use |
| `--json` | | Machine-readable output |
| `--port` / `WORMHOLE_PORT` | 34880 | Must match the plugin |
| `--bind` / `WORMHOLE_BIND` | 127.0.0.1 | Use `0.0.0.0` if Studio reaches the CLI over a virtual network (e.g. WSL2 without mirrored networking). See [Security](#security) first |

## Project file support

| On disk | In Studio | pull | push |
|---|---|---|---|
| directory | Folder | yes | yes |
| `X.server.luau` / `.client.luau` / `.luau` (`.lua` too) | Script / LocalScript / ModuleScript | yes | yes |
| `.plugin.luau`, `.legacy.luau`, `.local.luau`, `emitLegacyScripts` | RunContext variants | yes | yes |
| `init.*` in a directory | script with children | yes | yes |
| `X.meta.json`, `init.meta.json` | className, properties, attributes, `ignoreUnknownInstances` | yes | Disabled, RunContext, Tags, attributes |
| `X.rbxm`, `X.rbxmx` | any instance | yes | yes |
| `X.txt` | StringValue | yes | yes |
| `X.model.json` | instances described in JSON | yes | read only |
| `X.json`, `X.toml` | ModuleScript returning the data | yes | read only |
| nested `default.project.json` (packages) | per its tree | yes | read only |
| `$properties`, `$attributes`, `$ignoreUnknownInstances`, optional `$path`, `globIgnorePaths`, `servePlaceIds` | | yes | |
| `X.csv` | LocalizationTable | not yet | not yet |

Property values use Rojo's JSON format, implicit (`"Size": [1, 2, 3]`) or explicit (`"Size": {"Vector3": [1, 2, 3]}`). Implicit values are resolved against the property's real type in Studio.

Push only saves what the file format can express. A Folder's or script's other properties aren't saved, and a property change on an instance stored as `.model.json` has to be made in that file. Anything stored as `.rbxm` is saved completely.

## Using it with agents

[AGENTS.md](AGENTS.md) is the guide for AI agents. It covers which command to use when, how to check before overwriting either side, what each error means, and how several agents share one Studio. The CLI prints it with `wormhole agents`, and `wormhole --help` points agents there, so an agent told to "use wormhole" can find it. To set Wormhole up in a repo, follow [Adding Wormhole to a project](#adding-wormhole-to-a-project), or ask an agent to do it; the guide includes those steps.

In short:

1. Edit files in the repo, then `wormhole pull` to see them in Studio. After switching branches or worktrees, `wormhole pull` again. No ports, no reconnecting.
2. Edited something in Studio (for example through the Studio MCP server)? `wormhole push <instance path>` writes it back; then review it with `git diff`.
3. Need to check something in Studio or run tests there? `wormhole exec` runs Luau and returns its output and a pass/fail exit code.

Wormhole doesn't need the Studio MCP server, but they work together: anything changed in Studio through MCP can be saved to the repo with `wormhole push`.

## Output

Warnings and notes go to stdout, and stderr only carries errors that made a command fail, so the exit code alone says whether it worked. (PowerShell 5.1 shows anything on stderr as a `NativeCommandError` when you redirect with `2>&1`.) Every command that talks to Studio, and `map`, accepts `--json`.

Places are named after their published name, looked up once per Studio session. Until that's known (or for places that aren't published), the place is shown by id alone, never by a placeholder such as `Place1`.

## Troubleshooting

- **"no Roblox Studio session answered"**: Studio isn't open, the place is play-testing (only Edit mode answers), the plugin isn't installed (`wormhole plugin install`, then restart Studio), or Studio's HTTP permission prompt for Wormhole was denied. Re-allow it under *Plugins → Manage Plugins → Wormhole*. The Output window shows a `[Wormhole]` warning when requests fail for any reason other than "nothing is listening".
- **"refusing to push: ... changed since Studio last got them"**: the listed files changed after Studio got them (a `git checkout`, `git pull`, or an edit that wasn't pulled), so Studio's copies are older. Push a narrower target to save only what you changed in Studio, `wormhole pull` if the files are right, or `--force` if Studio should win.
- **"Studio holds ..., not this project"**: Studio was last pulled from another worktree. `wormhole pull` here switches it over.
- **"refusing to pull: Studio has N change(s) that were never pushed"**: Studio holds work that the worktree it came from doesn't have. Push it first (the message says where), or rerun with `--discard` if it isn't wanted.
- **"port 34880 is used by another program"**: something else holds the port. Free it, or change `DEFAULT_PORT` in `src/protocol.rs` and rebuild (the plugin is built with the same port).
- **"the Studio plugin speaks protocol ..."**: the plugin and CLI versions don't match. The CLI installs the matching plugin; restart Studio.
- **WSL**: the CLI finds the Windows plugins folder automatically. If Studio can't reach the CLI, enable WSL mirrored networking or run with `--bind 0.0.0.0`.

## Security

Wormhole trusts whatever is on the other end of its port, so know what that covers:

- **Other programs on your computer.** While a place is open in Edit mode, the plugin polls `localhost:34880` and does what the answer says, which includes replacing instances and running code. Any program that listens on that port can answer. Web pages can't use the CLI to reach your project: it rejects requests sent by a browser.
- **Other computers.** The CLI listens on `127.0.0.1` by default, which only your own computer can reach. With `--bind 0.0.0.0`, anyone on your network can connect while a command runs and pose as Studio: they could read what a pull sends or supply what a push writes. There is no password, so use it only on a network you trust, and prefer WSL mirrored networking.

If you don't want the plugin polling, disable it in Studio under *Plugins → Manage Plugins*.

## Development

```sh
cargo test                                         # unit tests
cargo build && lune run tests/e2e/run.luau -- target/debug/wormhole
```

The end-to-end test runs the real plugin code (taken from the built plugin model) inside a fake Studio made with Lune's Roblox library, against the real CLI, and checks pulls, pushes, round trips, errors, queueing and multiple Studio sessions. See [CLAUDE.md](CLAUDE.md) for the code layout.

To release, set `version` in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, merge that to `main`, then push a matching tag (`git tag v0.2.0 && git push origin v0.2.0`). `.github/workflows/release.yml` builds the downloads and creates the GitHub release itself, so don't create one by hand.

## License

MIT
