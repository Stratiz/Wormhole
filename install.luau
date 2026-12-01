--[[
	First-time setup for Wormhole. From a checkout of this repository run:

		lune run install

	It builds and installs the `wormhole` CLI with cargo, then installs the
	matching Studio plugin into Studio's plugins folder. Run it again after
	pulling a new version of this repository.

	Options (after `--`):
		--plugin-only        Skip the CLI build; install the plugin with the `wormhole` already on PATH
		--plugins-dir <dir>  Install the plugin into <dir> instead of Studio's plugins folder

	Works with Lune 0.8 and newer.
]]

local fs = require("@lune/fs")
local process = require("@lune/process")

local spawn = (process :: any).exec or (process :: any).spawn
local isWindows = process.os == "windows"
local exe = if isWindows then ".exe" else ""

local function fail(message: string): never
	print("\n[wormhole install] " .. message)
	process.exit(1)
	error(message)
end

local function step(message: string)
	print("\n[wormhole install] " .. message)
end

local function run(program: string, args: { string }): boolean
	local ok, result = pcall(spawn, program, args, { stdio = "inherit" })
	return ok and result.ok
end

local function capture(program: string, args: { string }): string?
	local ok, result = pcall(spawn, program, args)
	if ok and result.ok then
		return result.stdout
	end
	return nil
end

-- Options -------------------------------------------------------------------

local pluginOnly = false
local pluginsDir: string? = nil
do
	local args = process.args
	local index = 1
	while index <= #args do
		local arg = args[index]
		if arg == "--plugin-only" then
			pluginOnly = true
		elseif arg == "--plugins-dir" then
			index += 1
			pluginsDir = args[index] or fail("--plugins-dir needs a folder")
		else
			fail("unknown option " .. arg)
		end
		index += 1
	end
end

if not fs.isFile("Cargo.toml") or not fs.isDir("plugin/src") then
	fail("run this from the root of the wormhole repository (where Cargo.toml is)")
end

-- CLI -----------------------------------------------------------------------

local wormhole = "wormhole" .. exe

if not pluginOnly then
	if not capture("cargo", { "--version" }) then
		fail(
			"cargo was not found. Install Rust from https://rustup.rs and run this again,\n"
				.. "or download a prebuilt wormhole from the repository's releases, put it on your PATH\n"
				.. "and run `lune run install -- --plugin-only`."
		)
	end

	step("Building and installing the wormhole CLI (cargo install --path . --locked)...")
	if not run("cargo", { "install", "--path", ".", "--locked" }) then
		fail("cargo install failed; see the output above")
	end

	local cargoHome = process.env.CARGO_HOME
	if not cargoHome then
		local home = process.env.HOME or process.env.USERPROFILE or fail("cannot find your home directory")
		cargoHome = home .. "/.cargo"
	end
	local installed = cargoHome .. "/bin/" .. wormhole
	if fs.isFile(installed) then
		wormhole = installed
	end
end

-- Plugin --------------------------------------------------------------------

step("Installing the Studio plugin...")
local pluginArgs = { "plugin", "install" }
if pluginsDir then
	table.insert(pluginArgs, "--dir")
	table.insert(pluginArgs, pluginsDir)
end
if not run(wormhole, pluginArgs) then
	fail("could not install the plugin with `" .. wormhole .. "`; is it on your PATH?")
end

local onPath = capture("wormhole" .. exe, { "--version" }) ~= nil

print([[

[wormhole install] Done.

Next:
  1. Restart Roblox Studio (or open it) and open your place.
     The first time, Studio may ask whether Wormhole can connect to localhost: allow it.
  2. In a project with a default.project.json, run:
       wormhole status     check Studio is reachable
       wormhole pull       files -> Studio
       wormhole push --all Studio -> files
]])
if not onPath then
	print("Note: `wormhole` is not on your PATH yet. Add " .. (process.env.CARGO_HOME or "~/.cargo") .. "/bin to PATH.")
end
