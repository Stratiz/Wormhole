# Roblox Studio sync (Wormhole)

<!-- Paste this section into your game repo's CLAUDE.md or AGENTS.md. -->

This project syncs with Roblox Studio through the `wormhole` CLI. The repo is the source of truth; Studio is where code runs and gets tested. Nothing syncs automatically: run a command when you need files and Studio to agree.

## Commands

- `wormhole status`: check that Studio is open with the Wormhole plugin. Run this first if anything fails.
- `wormhole pull`: make Studio match the repo. Run it after editing files, after switching branches or worktrees, and before testing in Studio. `wormhole pull src/shared/Foo.luau` pulls one file or folder.
- `wormhole push <target>`: write instances from Studio back to the repo. Targets are instance paths (`ReplicatedStorage/Shared/Foo`) or repo paths. `wormhole push --all` pushes everything the project maps.
- `wormhole exec "<luau>"` (or a file path, or `-` for stdin): run Luau in Studio and get back what it printed and returned. Exits 1 if it errors. Use it to inspect the place, check that something works, or run tests. Changes it makes are one undo step in Studio.
- `wormhole map <path>`: show which file backs an instance, or which instance a file becomes. Doesn't need Studio.
- Add `--dry-run` to preview a pull or push, and `--json` for machine-readable output.

## Rules

- Prefer editing files in the repo, then `wormhole pull`. If you edit scripts or instances in Studio (for example through Studio MCP tools), `wormhole push` them right away so the repo stays the source of truth, then check the result with `git diff`.
- `push` mirrors a folder: files for instances that no longer exist in Studio are deleted. Push the narrowest target that covers your change, and `pull` first if Studio might be out of date (for example after switching branches).
- Don't use `wormhole exec` to make lasting changes to scripts; edit the files and `wormhole pull` instead, so the repo stays the source of truth.
- Studio must be in Edit mode, not play-testing, for commands to work.
- If a command says several Studio windows are open, add `--place <placeId or place name>`.
- An error saying an instance "is not mapped" means `default.project.json` has no `$path` covering it. Either move the instance under a mapped folder or add a mapping to the project file; don't work around it.
- Files defined by `.model.json`, `.json` or `.toml`, and nested package projects (`Packages/`), are read-only for push. Edit those files directly.
- After `wormhole pull`, Studio reflects the files; there is no need to restart Studio or reconnect anything.
