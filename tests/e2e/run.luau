--[[
	End-to-end test: the real plugin code (in a fake Studio) against the real CLI.

	Usage: lune run tests/e2e/run.luau -- <path to wormhole binary> [port]
]]

local fs = require("@lune/fs")
local process = require("@lune/process")
local roblox = require("@lune/roblox")
local serde = require("@lune/serde")
local task = require("@lune/task")

local FakeStudio = require("./fake_studio")

local function cliVersion(): string
	local manifest = fs.readFile("Cargo.toml")
	return string.match(manifest, '\nversion%s*=%s*"([^"]+)"') or "test"
end

local ROOT = string.gsub(process.cwd, "[/\\]$", "")
local BIN = process.args[1] or error("pass the path to the wormhole binary")
if not (string.match(BIN, "^/") or string.match(BIN, "^%a:[/\\]")) then
	BIN = ROOT .. "/" .. BIN
end
local PORT = tonumber(process.args[2]) or 34991
local WORK = ROOT .. "/target/e2e-" .. tostring(os.time()) .. "-" .. tostring(math.random(1000, 9999))

local Instance = roblox.Instance
local failures = 0
local checks = 0

local function check(condition: any, message: string)
	checks += 1
	if not condition then
		failures += 1
		print("  FAIL: " .. message)
	end
end

local function section(name: string)
	print("\n== " .. name)
end

local function write(path: string, contents: string)
	local dir = string.match(path, "^(.*)/[^/]+$")
	if dir then
		fs.writeDir(dir)
	end
	fs.writeFile(path, contents)
end

local function read(path: string): string?
	if fs.isFile(path) then
		return fs.readFile(path)
	end
	return nil
end

local function cli(projectDir: string, args: { string }, env: { [string]: string }?, stdin: string?)
	local fullEnv = { WORMHOLE_PORT = tostring(PORT), WORMHOLE_DISCOVERY_MS = "300" }
	for key, value in env or {} do
		fullEnv[key] = value
	end
	local result = process.spawn(BIN, args, { cwd = projectDir, env = fullEnv, stdin = stdin })
	print(string.format("$ wormhole %s  -> exit %d", table.concat(args, " "), result.code))
	if result.stdout ~= "" then
		print((string.gsub(result.stdout, "\n$", "")))
	end
	if result.stderr ~= "" then
		print((string.gsub(result.stderr, "\n$", "")))
	end
	return result
end

local function git(dir: string, args: { string })
	local full = { "-c", "user.name=Wormhole Test", "-c", "user.email=test@example.com" }
	table.move(args, 1, #args, #full + 1, full)
	local result = process.spawn("git", full, { cwd = dir })
	if not result.ok then
		error("git " .. table.concat(args, " ") .. " failed: " .. result.stderr)
	end
	return result
end

local function json(result): any
	local ok, value = pcall(serde.decode, "json", result.stdout)
	return if ok then value else {}
end

-- Fixture ------------------------------------------------------------------

local project = WORK .. "/game"
write(project .. "/default.project.json", serde.encode("json", {
	name = "Fixture",
	tree = {
		["$className"] = "DataModel",
		ReplicatedStorage = {
			Shared = { ["$path"] = "src/shared" },
		},
		ServerScriptService = {
			Server = { ["$path"] = "src/server" },
		},
		Workspace = {
			["$properties"] = { Gravity = 100, NotARealProperty = 1 },
			Map = { ["$path"] = "assets/Map.rbxm" },
		},
	},
}, true))
write(project .. "/src/shared/Util.luau", "local Util = {}\n\nreturn Util\n")
write(project .. "/src/shared/Config.json", '{"speed": 16, "name": "x"}')
write(project .. "/src/shared/Greeting.txt", "hello")
write(project .. "/src/shared/Lib/init.luau", "return require(script.Helper)\n")
write(project .. "/src/shared/Lib/Helper.luau", "return 42\n")
write(project .. "/src/shared/Thing.model.json", serde.encode("json", {
	className = "Configuration",
	attributes = { Speed = 5 },
	children = { { name = "Count", className = "IntValue", properties = { Value = 7 } } },
}))
write(project .. "/src/shared/notes.md", "not an instance")
write(project .. "/src/server/Main.server.luau", "print('main')\r\n")
write(project .. "/src/server/Main.meta.json", serde.encode("json", {
	properties = { Disabled = true },
	attributes = { Level = 3, Spawn = { Vector3 = { 1, 2, 3 } } },
}))
write(project .. "/src/server/Client.client.luau", "print('client')\n")

do
	local map = Instance.new("Model")
	map.Name = "WhateverName"
	local part = Instance.new("Part")
	part.Name = "Floor"
	part.Size = roblox.Vector3.new(10, 1, 10)
	part.Parent = map
	write(project .. "/assets/Map.rbxm", roblox.serializeModel({ map }))
end

-- The fixture is its own repository, so Wormhole keeps its records in its .git.
git(project, { "init", "-q", "-b", "main" })
git(project, { "add", "-A" })
git(project, { "commit", "-q", "-m", "fixture" })

-- Studio ---------------------------------------------------------------------

local VERSION = cliVersion()
local PLUGIN_MODEL = WORK .. "/Wormhole.rbxm"
fs.writeDir(WORK)
do
	local built = process.spawn(BIN, { "plugin", "build", "-o", PLUGIN_MODEL })
	if not built.ok then
		error("wormhole plugin build failed: " .. built.stderr)
	end
end
local function newStudio(placeName: string, placeId: number)
	return FakeStudio.new({
		pluginModel = PLUGIN_MODEL,
		port = PORT,
		placeName = placeName,
		placeId = placeId,
		version = VERSION,
	})
end
local studio = newStudio("Fixture Place", 1234)
do
	local stale = Instance.new("ModuleScript")
	stale.Name = "Stale"
	local shared = Instance.new("Folder")
	shared.Name = "Shared"
	shared.Parent = studio.game:GetService("ReplicatedStorage")
	stale.Parent = shared
	local baseplate = Instance.new("Part")
	baseplate.Name = "Baseplate"
	baseplate.Parent = studio.game:GetService("Workspace")
end
studio.start()

-- Tests ----------------------------------------------------------------------

local testsOk, testsError = pcall(function()

	section("status")
	do
		local result = cli(project, { "status", "--json" })
		check(result.code == 0, "status exits 0")
		local body = json(result)
		check(body.session and body.session.placeName == "Fixture Place", "status reports the place name")
		check(body.session and body.session.placeId == 1234, "status reports the placeId")
	end

	section("pull (first)")
	do
		local result = cli(project, { "pull" })
		check(result.code == 0, "pull exits 0")
		local util = studio:find("ReplicatedStorage/Shared/Util")
		check(util and util.ClassName == "ModuleScript", "Util is a ModuleScript")
		check(util and util.Source == "local Util = {}\n\nreturn Util\n", "Util source matches")
		local config = studio:find("ReplicatedStorage/Shared/Config")
		check(config and config.ClassName == "ModuleScript" and string.find(config.Source, "speed = 16", 1, true), "Config.json became a module")
		local greeting = studio:find("ReplicatedStorage/Shared/Greeting")
		check(greeting and greeting.ClassName == "StringValue" and greeting.Value == "hello", "Greeting.txt became a StringValue")
		local lib = studio:find("ReplicatedStorage/Shared/Lib")
		check(lib and lib.ClassName == "ModuleScript", "Lib/init.luau made Lib a ModuleScript")
		check(studio:find("ReplicatedStorage/Shared/Lib/Helper") ~= nil, "Lib has its Helper child")
		local thing = studio:find("ReplicatedStorage/Shared/Thing")
		check(thing and thing.ClassName == "Configuration" and thing:GetAttribute("Speed") == 5, "model.json instance with attributes")
		local count = studio:find("ReplicatedStorage/Shared/Thing/Count")
		check(count and count.Value == 7, "model.json child with property")
		check(studio:find("ReplicatedStorage/Shared/Stale") == nil, "stale Studio module removed")
		check(studio:find("ReplicatedStorage/Shared/notes") == nil, "unknown file types ignored")
		local main = studio:find("ServerScriptService/Server/Main")
		check(main and main.ClassName == "Script", "Main is a Script")
		check(main and main.Source == "print('main')\n", "CRLF normalized to LF")
		check(main and main.Disabled == true, "meta Disabled applied")
		check(main and main:GetAttribute("Level") == 3, "meta attribute applied")
		check(main and main:GetAttribute("Spawn") == roblox.Vector3.new(1, 2, 3), "explicit Vector3 attribute applied")
		local client = studio:find("ServerScriptService/Server/Client")
		check(client and client.ClassName == "LocalScript", "Client is a LocalScript")
		local map = studio:find("Workspace/Map")
		check(map and map.ClassName == "Model" and map:FindFirstChild("Floor"), "Map.rbxm loaded and renamed")
		check(studio:find("Workspace/Baseplate") ~= nil, "unmapped Workspace children are kept")
		check(studio.game:GetService("Workspace").Gravity == 100, "$properties applied to Workspace")
		check(table.find(studio.history, "finish:Commit") ~= nil, "pull was one committed undo step")
	end

	section("output")
	do
		local dry = cli(project, { "pull", "--dry-run" })
		check(string.find(dry.stdout, "instances: 0 would be created", 1, true) ~= nil, "pull counts are labeled as instances")
		check(dry.stderr == "", "a clean pull writes nothing to stderr")
		check(string.find(dry.stdout, "skipped 1 property plugins can't set", 1, true) ~= nil, "properties plugins can't set are one note")
		check(string.find(dry.stdout, "Workspace.NotARealProperty", 1, true) ~= nil, "the note names the property")
		check(not string.find(dry.stdout, "warning:", 1, true), "they are not warnings")
	end

	section("scripts outside mapped folders")
	do
		local probe = Instance.new("Script")
		probe.Name = "ProbeServer"
		probe.Parent = studio.game:GetService("Workspace")
		local loose = Instance.new("ModuleScript")
		loose.Name = "Loose"
		loose.Parent = studio.game:GetService("ServerScriptService")

		local status = cli(project, { "status" })
		check(string.find(status.stdout, "2 script(s) outside the mapped folders", 1, true) ~= nil, "status counts unmapped scripts")
		check(string.find(status.stdout, "ServerScriptService/Loose, Workspace/ProbeServer", 1, true) ~= nil, "status names them")
		check(json(cli(project, { "status", "--json" })).unmappedScriptCount == 2, "status --json reports them")
		local dry = cli(project, { "push", "--all", "--dry-run" })
		check(string.find(dry.stdout, "Workspace/ProbeServer", 1, true) ~= nil, "a dry-run push lists them")

		probe:Destroy()
		loose:Destroy()
		local clean = cli(project, { "status" })
		check(string.find(clean.stdout, "no scripts outside the mapped folders", 1, true) ~= nil, "status says when there are none")
	end

	section("pull (again, nothing changed)")
	do
		local result = cli(project, { "pull", "--json" })
		local body = json(result)
		check(result.code == 0, "second pull exits 0")
		check(body.result and body.result.created == 0 and body.result.updated == 0 and body.result.removed == 0, "second pull changes nothing")
	end

	section("pull a single file")
	do
		write(project .. "/src/shared/Util.luau", "local Util = {}\nUtil.version = 2\nreturn Util\n")
		local result = cli(project, { "pull", "src/shared/Util.luau", "--json" })
		local body = json(result)
		check(result.code == 0, "targeted pull exits 0")
		check(body.result and body.result.updated == 1, "targeted pull updates one instance")
		check(studio:find("ReplicatedStorage/Shared/Util").Source == "local Util = {}\nUtil.version = 2\nreturn Util\n", "Util updated")
	end

	section("dry-run pull")
	do
		write(project .. "/src/shared/Fresh.luau", "return 'fresh'\n")
		local result = cli(project, { "pull", "--dry-run", "--json" })
		local body = json(result)
		check(body.result and body.result.created == 1, "dry run reports one creation")
		check(studio:find("ReplicatedStorage/Shared/Fresh") == nil, "dry run does not change Studio")
		fs.removeFile(project .. "/src/shared/Fresh.luau")
	end

	section("edit in Studio, then push")
	do
		local shared = studio:find("ReplicatedStorage/Shared")
		local util = shared:FindFirstChild("Util")
		util.Source = "local Util = {}\nUtil.edited = true\nreturn Util\n"
		local inner = Instance.new("ModuleScript")
		inner.Name = "Inner"
		inner.Source = "return 'inner'\n"
		inner.Parent = util

		local newModule = Instance.new("ModuleScript")
		newModule.Name = "NewModule"
		newModule.Source = "return {}\n"
		newModule:AddTag("Fresh")
		newModule.Parent = shared

		local sub = Instance.new("Folder")
		sub.Name = "Sub"
		sub:SetAttribute("Color", roblox.Color3.new(1, 0, 0))
		sub.Parent = shared
		local run = Instance.new("Script")
		run.Name = "Run"
		run.Source = "print('run')\n"
		run.RunContext = roblox.Enum.RunContext.Client
		run.Parent = sub

		shared:FindFirstChild("Greeting"):Destroy()

		local part = Instance.new("Part")
		part.Name = "Crate"
		part.Parent = shared

		local main = studio:find("ServerScriptService/Server/Main")
		main.Source = "print('main v2')\n"
		main:SetAttribute("Level", 4)

		local result = cli(project, { "push", "ReplicatedStorage/Shared", "src/server/Main.server.luau" })
		check(result.code == 0, "push exits 0")

		local src = project .. "/src/shared"
		check(read(src .. "/Util.luau") == nil, "Util.luau replaced by a folder")
		check(read(src .. "/Util/init.luau") == "local Util = {}\nUtil.edited = true\nreturn Util\n", "Util/init.luau has the edited source")
		check(read(src .. "/Util/Inner.luau") == "return 'inner'\n", "Inner module written")
		check(read(src .. "/NewModule.luau") == "return {}\n", "new module written")
		local newMeta = read(src .. "/NewModule.meta.json")
		check(newMeta and string.find(newMeta, "Fresh", 1, true), "tags saved to meta.json")
		check(read(src .. "/Sub/Run.server.luau") == "print('run')\n", "script in new folder written")
		local runMeta = read(src .. "/Sub/Run.meta.json")
		check(runMeta and string.find(runMeta, '"RunContext": "Client"', 1, true), "RunContext kept in meta.json")
		local subMeta = read(src .. "/Sub/init.meta.json")
		check(subMeta and string.find(subMeta, '"Color3"', 1, true), "folder attribute saved")
		check(read(src .. "/Greeting.txt") == nil, "deleted StringValue removed from disk")
		check(fs.isFile(src .. "/Crate.rbxm"), "non-script instance saved as rbxm")
		check(read(src .. "/Config.json") == '{"speed": 16, "name": "x"}', "read-only json untouched")
		check(fs.isFile(src .. "/Thing.model.json"), "model.json untouched")
		check(read(src .. "/notes.md") == "not an instance", "unknown files untouched")
		check(read(src .. "/Lib/Helper.luau") == "return 42\n", "unchanged files untouched")
		check(read(project .. "/src/server/Main.server.luau") == "print('main v2')\r\n", "CRLF line endings preserved")
		local mainMeta = serde.decode("json", read(project .. "/src/server/Main.meta.json") or "{}")
		check(mainMeta.properties and mainMeta.properties.Disabled == true, "Disabled preserved")
		check(mainMeta.attributes and mainMeta.attributes.Level == 4, "attribute change saved")
		check(mainMeta.attributes and mainMeta.attributes.Spawn and mainMeta.attributes.Spawn.Vector3, "typed attribute round-trips")

		local crateFile = read(src .. "/Crate.rbxm")
		local crate = if crateFile then roblox.deserializeModel(crateFile) else {}
		check(#crate == 1 and crate[1].ClassName == "Part" and crate[1].Name == "Crate", "rbxm content is the part")
	end

	section("data modules on push")
	do
		local quiet = cli(project, { "push", "ReplicatedStorage/Shared", "--dry-run" })
		check(string.find(quiet.stdout, "files: 0 would be added", 1, true) ~= nil, "push counts are labeled as files")
		check(string.find(quiet.stdout, "1 data module(s) (.json/.toml) match their files", 1, true) ~= nil, "matching data modules are one summary line")
		check(string.find(quiet.stdout, "1 instance(s) from .model.json files", 1, true) ~= nil, "model.json instances are summarized too")
		check(not string.find(quiet.stdout, "Config.json", 1, true), "the files aren't listed without --verbose")
		check(quiet.stderr == "", "a clean dry-run push writes nothing to stderr")

		local verbose = cli(project, { "push", "ReplicatedStorage/Shared", "--dry-run", "--verbose" })
		check(string.find(verbose.stdout, "ReplicatedStorage/Shared/Config <- src/shared/Config.json", 1, true) ~= nil, "--verbose lists them")

		local config = studio:find("ReplicatedStorage/Shared/Config")
		local original = config.Source
		config.Source = "return { speed = 99 }\n"
		local differs = cli(project, { "push", "ReplicatedStorage/Shared", "--dry-run" })
		check(string.find(differs.stdout, "warning: ReplicatedStorage/Shared/Config: Studio's version differs from the .json module src/shared/Config.json", 1, true) ~= nil, "a data module that differs still warns")
		config.Source = original
	end

	section("push again is a no-op")
	do
		local result = cli(project, { "push", "--all", "--json" })
		local body = json(result)
		local report = body.report or {}
		check(result.code == 0, "push --all exits 0")
		check(#(report.added or { 1 }) == 0 and #(report.modified or { 1 }) == 0 and #(report.deleted or { 1 }) == 0, "push --all after push changes nothing")
	end

	section("pull after push is a no-op")
	do
		local result = cli(project, { "pull", "--json" })
		local body = json(result)
		local r = body.result or {}
		check(r.created == 0 and r.updated == 0 and r.removed == 0, "round trip is stable")
	end

	section("push a brand-new nested instance")
	do
		local brand = Instance.new("Folder")
		brand.Name = "Brand"
		local deep = Instance.new("ModuleScript")
		deep.Name = "Deep"
		deep.Source = "return 'deep'\n"
		deep.Parent = brand
		brand.Parent = studio:find("ReplicatedStorage/Shared")
		local result = cli(project, { "push", "ReplicatedStorage/Shared/Brand/Deep" })
		check(result.code == 0, "push of a new nested path exits 0")
		check(read(project .. "/src/shared/Brand/Deep.luau") == "return 'deep'\n", "new folder and module written")
	end

	section("errors")
	do
		local result = cli(project, { "push", "Workspace/Baseplate" })
		check(result.code ~= 0, "pushing an unmapped instance fails")
		check(string.find(result.stderr, "not mapped", 1, true) ~= nil, "error explains the instance is not mapped")

		local missing = cli(project, { "pull", "ReplicatedStorage/Nope" })
		check(missing.code ~= 0, "pulling an unknown path fails")
	end

	section("deleting in Studio, then pushing the instance")
	do
		studio:find("ReplicatedStorage/Shared/NewModule"):Destroy()
		local result = cli(project, { "push", "ReplicatedStorage/Shared/NewModule" })
		check(result.code == 0, "push of a deleted instance exits 0")
		check(read(project .. "/src/shared/NewModule.luau") == nil, "its file is removed")
		check(read(project .. "/src/shared/NewModule.meta.json") == nil, "its meta file is removed")
	end

	section("exec")
	do
		local result = cli(project, { "exec", "print('hello', 1) warn('careful') return 1 + 1, workspace, nil" })
		check(result.code == 0, "exec exits 0")
		check(string.find(result.stdout, "hello 1\n", 1, true) ~= nil, "prints are captured")
		check(string.find(result.stdout, "warning: careful", 1, true) ~= nil, "warnings are captured")
		check(string.find(result.stdout, "-> 2\n-> Workspace\n-> nil", 1, true) ~= nil, "return values are shown")

		local changed = cli(project, { "exec", "local f = Instance.new('Folder') f.Name = 'FromExec' f.Parent = workspace" })
		check(changed.code == 0, "exec that edits the place exits 0")
		check(studio:find("Workspace/FromExec") ~= nil, "exec changes the place")
		check(table.find(studio.history, "begin:Wormhole exec") ~= nil, "exec is one undo step")

		local runtime = cli(project, { "exec", "print('before') local t = nil\nreturn t.field" })
		check(runtime.code == 1, "a runtime error exits 1")
		check(string.find(runtime.stdout, "before", 1, true) ~= nil, "output before the error is kept")
		check(string.find(runtime.stderr, "attempt to index nil", 1, true) ~= nil, "the error message is shown")
		-- Studio reports `exec:2:`, Lune `[string "exec"]:2:`.
		check(string.find(runtime.stderr, 'exec"?%]?:2:') ~= nil, "the error points at the line")
		check(string.find(runtime.stderr, "Wormhole", 1, true) == nil, "Wormhole's own frames are hidden")

		local syntax = cli(project, { "exec", "return (" })
		check(syntax.code == 1, "a syntax error exits 1")
		check(string.find(syntax.stderr, "could not compile", 1, true) ~= nil, "syntax errors are reported as such")

		local yielding = cli(project, { "exec", "task.wait(0.2) return 'done'" })
		check(yielding.code == 0 and string.find(yielding.stdout, "-> done", 1, true) ~= nil, "yielding code finishes")

		local slow = cli(project, { "exec", "print('starting') task.wait(30)", "--timeout", "3" })
		check(slow.code == 1, "code that runs too long exits 1")
		check(string.find(slow.stderr, "still running after 1s", 1, true) ~= nil, "the timeout is explained")
		check(string.find(slow.stdout, "starting", 1, true) ~= nil, "output before the timeout is kept")

		write(project .. "/scripts/count.luau", "return #game:GetService('ReplicatedStorage').Shared:GetChildren() > 0\n")
		local fromFile = cli(project, { "exec", "scripts/count.luau" })
		check(fromFile.code == 0 and string.find(fromFile.stdout, "-> true", 1, true) ~= nil, "code can come from a file")

		local fromStdin = cli(project, { "exec", "-" }, nil, "print('from stdin')")
		check(fromStdin.code == 0 and string.find(fromStdin.stdout, "from stdin", 1, true) ~= nil, "code can come from stdin")

		local threaded = cli(project, { "exec", "task.spawn(function() print('from a thread') end)" })
		check(string.find(threaded.stdout, "from a thread", 1, true) ~= nil, "output from spawned threads is captured")

		local asJson = cli(project, { "exec", "print('x') return {a = 1}", "--json" })
		local body = json(asJson)
		check(body.result and body.result.ok == true, "json result reports ok")
		check(body.result and body.result.output and body.result.output[1].text == "x", "json result has the output")
		check(body.result and body.result.returns and body.result.returns[1] == '{"a":1}', "tables are returned as JSON")
	end

	section("pull keeps unpushed Studio work")
	do
		local shared = studio:find("ReplicatedStorage/Shared")
		shared:FindFirstChild("Util").Source = "return 'unpushed edit'\n"
		local fresh = Instance.new("ModuleScript")
		fresh.Name = "Unpushed"
		fresh.Source = "return 'made in studio'\n"
		fresh.Parent = shared

		local refused = cli(project, { "pull" })
		check(refused.code == 1, "pull refuses while Studio holds unpushed changes")
		check(string.find(refused.stderr, "M src/shared/Util/init.luau", 1, true) ~= nil, "the refusal lists the edited script")
		check(string.find(refused.stderr, "A src/shared/Unpushed.luau", 1, true) ~= nil, "the refusal lists the new script")
		check(shared:FindFirstChild("Util").Source == "return 'unpushed edit'\n", "the edit is still in Studio")
		check(shared:FindFirstChild("Unpushed") ~= nil, "the new script is still in Studio")

		local preview = cli(project, { "pull", "--dry-run" })
		check(preview.code == 0, "a dry-run pull still works")
		check(string.find(preview.stdout, "a real pull would refuse", 1, true) ~= nil, "the dry run warns")

		local unrelated = cli(project, { "pull", "src/shared/Lib/Helper.luau" })
		check(unrelated.code == 0, "pulling something else still works")

		local saved = cli(project, { "push", "ReplicatedStorage/Shared/Util", "ReplicatedStorage/Shared/Unpushed" })
		check(saved.code == 0, "pushing the changes works")
		check(cli(project, { "pull" }).code == 0, "after pushing, the pull goes through")
		check(shared:FindFirstChild("Util").Source == "return 'unpushed edit'\n", "and keeps the saved edit")

		studio:find("Workspace/Map/Floor").Name = "Moved"
		local model = cli(project, { "pull" })
		check(model.code == 1, "an edited model blocks the pull too")
		check(string.find(model.stderr, "M assets/Map.rbxm", 1, true) ~= nil, "the refusal lists the model file")

		shared:FindFirstChild("Util").Source = "return 'throw this away'\n"
		local discarded = cli(project, { "pull", "--discard" })
		check(discarded.code == 0, "--discard pulls anyway")
		check(shared:FindFirstChild("Util").Source == "return 'unpushed edit'\n", "--discard reverts the script")
		check(studio:find("Workspace/Map/Floor") ~= nil and studio:find("Workspace/Map/Moved") == nil, "--discard reverts the model")
		check(cli(project, { "pull" }).code == 0, "afterwards pulls go through again")
	end

	section("local overrides")
	do
		local made = cli(project, { "override", "src/shared/Lib/Helper.luau" })
		check(made.code == 0, "override exits 0")
		local copy = project .. "/.wormhole/overrides/src/shared/Lib/Helper.luau"
		check(read(copy) == "return 42\n", "the override starts as a copy of the file")
		check(read(project .. "/.wormhole/.gitignore") ~= nil, ".wormhole ignores itself")
		write(copy, "return 'local override'\n")
		local untracked = git(project, { "status", "--porcelain" }).stdout
		check(not string.find(untracked, ".wormhole", 1, true), "git doesn't see the override")

		local pulled = cli(project, { "pull" })
		check(pulled.code == 0, "pull with an override works")
		check(string.find(pulled.stdout, "local overrides sent instead of the files: src/shared/Lib/Helper.luau", 1, true) ~= nil, "pull says it sent the override")
		local helper = studio:find("ReplicatedStorage/Shared/Lib/Helper")
		check(helper.Source == "return 'local override'\n", "Studio gets the override")

		local pushed = cli(project, { "push", "ReplicatedStorage/Shared" })
		check(pushed.code == 0, "push works with an override in place")
		check(read(project .. "/src/shared/Lib/Helper.luau") == "return 42\n", "push never writes the override into the file")
		check(string.find(pushed.stdout, "with a local override left alone", 1, true) ~= nil, "push says it left the file alone")
		check(string.find(cli(project, { "status" }).stdout, "local overrides", 1, true) ~= nil, "status lists overrides")

		helper.Source = "return 'edited in studio'\n"
		local warned = cli(project, { "push", "ReplicatedStorage/Shared", "--dry-run" })
		check(string.find(warned.stdout, "has a local override", 1, true) ~= nil, "push warns when Studio changed an overridden module")
		local guarded = cli(project, { "pull" })
		check(guarded.code == 1 and string.find(guarded.stderr, "src/shared/Lib/Helper.luau", 1, true) ~= nil, "pull won't silently drop that change")

		fs.removeFile(copy)
		local restored = cli(project, { "pull", "--discard" })
		check(restored.code == 0, "pull --discard works")
		check(studio:find("ReplicatedStorage/Shared/Lib/Helper").Source == "return 42\n", "without the override, Studio gets the file again")
	end

	section("status knows what Studio holds")
	do
		local result = cli(project, { "status", "--json" })
		local body = json(result)
		check(body.studioHoldsThisProject == true, "Studio holds this project after syncing")
		check(body.drift and #body.drift.changed == 0 and #body.drift.added == 0, "nothing changed since the last sync")
		check(body.project and body.project.branch == "main", "status reports the branch")
	end

	section("git checkout without a pull")
	do
		git(project, { "add", "-A" })
		git(project, { "commit", "-q", "-m", "synced state" })
		git(project, { "checkout", "-q", "-b", "feature" })
		write(project .. "/src/shared/Lib/Helper.luau", "return 43 -- feature\n")
		write(project .. "/src/shared/FeatureOnly.luau", "return 'feature'\n")
		git(project, { "add", "-A" })
		git(project, { "commit", "-q", "-m", "feature work" })
		git(project, { "checkout", "-q", "main" })
		git(project, { "checkout", "-q", "feature" })

		local status = cli(project, { "status", "--json" })
		local drift = json(status).drift or {}
		check(table.find(drift.changed or {}, "src/shared/Lib/Helper.luau") ~= nil, "status lists files changed by the checkout")
		check(table.find(drift.added or {}, "src/shared/FeatureOnly.luau") ~= nil, "status lists files added by the checkout")

		local exec = cli(project, { "exec", "return 1" })
		check(string.find(exec.stdout, "changed since Studio last got them", 1, true) ~= nil, "exec warns that Studio runs older code")

		studio:find("ReplicatedStorage/Shared/Util").Source = "return 'edited after checkout'\n"
		local preview = cli(project, { "push", "ReplicatedStorage/Shared", "--dry-run" })
		check(preview.code == 0, "a dry run still works")
		check(string.find(preview.stdout, "a real push would refuse", 1, true) ~= nil, "the dry run warns about the conflict")

		local refused = cli(project, { "push", "ReplicatedStorage/Shared" })
		check(refused.code == 1, "push refuses to overwrite files Studio has older copies of")
		check(string.find(refused.stderr, "src/shared/Lib/Helper.luau", 1, true) ~= nil, "the refusal names the changed file")
		check(string.find(refused.stderr, "src/shared/FeatureOnly.luau", 1, true) ~= nil, "the refusal names the file Studio never had")
		check(string.find(refused.stderr, "narrower target", 1, true) ~= nil, "the refusal suggests a narrower push")
		check(read(project .. "/src/shared/Lib/Helper.luau") == "return 43 -- feature\n", "the changed file is untouched")
		check(read(project .. "/src/shared/FeatureOnly.luau") ~= nil, "the new file is not deleted")
		check(not string.find(read(project .. "/src/shared/Util/init.luau") or "", "edited after checkout", 1, true), "nothing at all was written")

		local narrow = cli(project, { "push", "ReplicatedStorage/Shared/Util" })
		check(narrow.code == 0, "a narrower push of only the edited instance goes through")
		check(read(project .. "/src/shared/Util/init.luau") == "return 'edited after checkout'\n", "the narrow push saves the edit")

		local pulled = cli(project, { "pull" })
		check(pulled.code == 0, "pulling the branch works")
		check(string.find(pulled.stdout, "Studio switched from branch main", 1, true) ~= nil, "pull reports the branch switch")
		check(studio:find("ReplicatedStorage/Shared/FeatureOnly") ~= nil, "Studio has the branch's files")

		studio:find("ReplicatedStorage/Shared/Util").Source = "return 'edited after pull'\n"
		local pushed = cli(project, { "push", "ReplicatedStorage/Shared" })
		check(pushed.code == 0, "after pulling, the push goes through")
		check(read(project .. "/src/shared/Util/init.luau") == "return 'edited after pull'\n", "the Studio edit is saved")
		check(read(project .. "/src/shared/Lib/Helper.luau") == "return 43 -- feature\n", "the branch's file survives")
	end

	section("switching worktrees")
	do
		git(project, { "add", "-A" })
		git(project, { "commit", "-q", "-m", "after push" })
		local other = WORK .. "/game-wt2"
		git(project, { "worktree", "add", "-q", "-b", "wt2", other })
		write(other .. "/src/server/Client.client.luau", "print('client from wt2')\n")

		local pulled = cli(other, { "pull" })
		check(pulled.code == 0, "pulling another worktree works")
		check(string.find(pulled.stdout, "Studio switched to this project", 1, true) ~= nil, "pull reports switching worktrees")

		local status = cli(project, { "status", "--json" })
		check(json(status).studioHoldsThisProject == false, "the first worktree's status says Studio holds another project")
		local readable = cli(project, { "status" })
		check(string.find(readable.stdout, "Run `wormhole pull` here to switch Studio", 1, true) ~= nil, "status says how to switch")

		local exec = cli(project, { "exec", "return 1" })
		check(string.find(exec.stdout, "game-wt2", 1, true) ~= nil, "exec says Studio holds the other worktree")

		local before = read(project .. "/src/server/Client.client.luau")
		local refused = cli(project, { "push", "ServerScriptService/Server" })
		check(refused.code == 1, "push from the other worktree is refused")
		check(string.find(refused.stderr, "game-wt2", 1, true) ~= nil, "the refusal names the worktree Studio holds")
		check(read(project .. "/src/server/Client.client.luau") == before, "no files were written")

		local forced = cli(project, { "push", "ServerScriptService/Server", "--force" })
		check(forced.code == 0, "--force pushes anyway")
		check(read(project .. "/src/server/Client.client.luau") == "print('client from wt2')\n", "--force copies Studio's content")
		check(json(cli(project, { "status", "--json" })).studioHoldsThisProject == true, "after pushing, Studio matches this project")
	end

	section("two commands at once")
	do
		local results = {}
		for index = 1, 2 do
			task.spawn(function()
				results[index] = process.spawn(BIN, { "status" }, {
					cwd = project,
					env = { WORMHOLE_PORT = tostring(PORT), WORMHOLE_DISCOVERY_MS = "300" },
				})
			end)
		end
		local waited = 0
		while (results[1] == nil or results[2] == nil) and waited < 40 do
			waited += task.wait(0.25)
		end
		check(results[1] and results[1].ok, "first concurrent command succeeds")
		check(results[2] and results[2].ok, "second concurrent command waits its turn and succeeds")
	end

	section("two Studio sessions")
	do
		local other = WORK .. "/other"
		fs.writeDir(other)
		write(other .. "/default.project.json", fs.readFile(project .. "/default.project.json"))
		fs.writeDir(other .. "/src/shared")
		fs.writeDir(other .. "/src/server")
		fs.writeDir(other .. "/assets")
		fs.writeFile(other .. "/assets/Map.rbxm", fs.readFile(project .. "/assets/Map.rbxm"))

		local second = newStudio("Second Place", 999)
		second.start()
		task.wait(1.5)

		local ambiguous = cli(other, { "status" })
		check(ambiguous.code ~= 0, "two sessions without a target is an error")
		check(string.find(ambiguous.stderr, "Second Place", 1, true) ~= nil, "the error lists the sessions")

		local fresh = cli(other, { "pull", "--place", "999" })
		check(fresh.code == 0, "pulling into a Studio that hasn't synced yet works")
		check(string.find(fresh.stdout, "couldn't check Studio for unpushed changes", 1, true) ~= nil, "and says it couldn't check for unpushed changes")

		local targeted = cli(other, { "status", "--place", "999", "--json" })
		check(targeted.code == 0 and json(targeted).session.placeName == "Second Place", "--place picks the session")

		second:stop()
	end

	section("services mapped with $path")
	do
		local services = WORK .. "/services"
		write(services .. "/default.project.json", serde.encode("json", {
			name = "Services",
			tree = {
				["$className"] = "DataModel",
				ReplicatedFirst = { ["$path"] = "src/first" },
				StarterPlayer = {
					StarterPlayerScripts = { ["$path"] = "src/player" },
				},
			},
		}, true))
		write(services .. "/src/first/Loader.client.luau", "print('loader')\n")
		write(services .. "/src/player/Main.client.luau", "print('player')\n")

		local pulled = cli(services, { "pull" })
		check(pulled.code == 0, "pulling services mapped with $path works")
		check(not string.find(pulled.stderr, "skipped", 1, true), "no service is skipped")
		local loader = studio:find("ReplicatedFirst/Loader")
		check(loader and loader.ClassName == "LocalScript", "ReplicatedFirst gets its scripts")
		local scripts = studio.game:GetService("StarterPlayer"):FindFirstChild("StarterPlayerScripts")
		check(scripts and scripts.ClassName == "StarterPlayerScripts", "StarterPlayerScripts keeps its class")
		check(studio:find("StarterPlayer/StarterPlayerScripts/Main") ~= nil, "StarterPlayerScripts gets its scripts")
	end

end)
if not testsOk then
	failures += 1
	print("  FAIL: the test script errored: " .. tostring(testsError))
end

studio:stop()
task.wait(1.2)

print(string.format("\n%d checks, %d failed", checks, failures))
if failures > 0 then
	print("(test files kept in " .. WORK .. ")")
	process.exit(1)
end
fs.removeDir(WORK)
process.exit(0)
