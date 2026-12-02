# Working on Wormhole

Wormhole is a Rust CLI plus a Luau Studio plugin that sync a Rojo-style project with Roblox Studio on demand. Read README.md for behavior; this file is about the code.

## Layout

- `src/main.rs`: CLI (clap) and the pull / push / exec / status / map / sourcemap / plugin commands.
- `src/project.rs`: parses `*.project.json`.
- `src/snapshot.rs`: builds the instance tree from the project and files (Rojo rules). Each instance records its `Backing` (which files define it) so push can write back to the same place.
- `src/writer.rs`: push. Reconciles Studio's tree with the snapshot and writes, moves or deletes files. Mirrors directories; never deletes project mounts, nested projects or unknown files.
- `src/bridge.rs`: one-shot HTTP bridge. Binds the fixed port, waits for a plugin poll, picks a Studio session, sends the command, waits for the result. Queues behind other wormhole commands holding the port.
- `src/protocol.rs`: wire types shared with the plugin. `PROTOCOL_VERSION` must be bumped when the plugin and CLI stop being compatible; `DEFAULT_PORT` is compiled into the plugin.
- `src/models.rs`: rbxm/rbxmx conversion and content comparison.
- `src/sync.rs`, `src/baseline.rs`, `src/git.rs`: knowing what Studio holds. The plugin remembers the last pull's source (project, branch, commit) in `plugin/src/State.luau` and reports it as `SessionInfo.last_sync`. `Baseline` records per worktree (in its git dir) the hash of every file Studio last got. Push refuses on a different project or on files changed since (`--force` overrides); status and exec report drift.
- `build.rs`: packs `plugin/src` into `Wormhole.rbxm` (embedded in the binary). `init.server.luau` becomes the plugin Script; other files become ModuleScripts; a `Config` module carries version, protocol and port.
- `plugin/src`: the Studio plugin. `Pull.luau` applies trees, `Push.luau` exports them, `Exec.luau` runs code for `wormhole exec` (output comes from LogService), `Values.luau` converts Rojo JSON values, `Services.luau` is the only place engine services are fetched (tests swap it).
- `AGENTS.md`: the guide for agents *using* Wormhole in game repos. It is compiled into the binary and printed by `wormhole agents`, so update it whenever commands, flags, messages or behavior change; a unit test checks it mentions every subcommand.
- `install.luau`: the Lune installer (`lune run install`). Must keep working on Lune 0.8 (`process.spawn`) and newer (`process.exec`).

## Tests

```sh
cargo test
cargo build && lune run tests/e2e/run.luau -- target/debug/wormhole
```

The e2e test loads the plugin from `wormhole plugin build` output into `tests/e2e/fake_studio.luau` (Lune's Roblox library plus shims for HttpService, SerializationService, ChangeHistoryService, LogService and `loadstring`) and drives it with the real CLI. Add a scenario there for any change in pull/push behavior. Lune limitations to remember: instances are not stable table keys (the harness swaps `ModelCache`), `Enabled`, `PlaceId` and some newer properties are missing, and `roblox.implementProperty` crashes on 0.8.9.

## Conventions

- Plugin code must tolerate empty tables encoded as either `[]` or `{}`; Rust uses `lenient_vec` / `lenient_map` for this.
- Anything the plugin cannot represent must fail loudly rather than drop data: push errors keep existing files; pull warnings are printed by the CLI.
- Keep CLI output short and stable; agents read it. Commands that talk to Studio (and `map`) support `--json`.
