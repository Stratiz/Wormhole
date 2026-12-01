--[[
	Runs one command received from the CLI and returns the result table.
]]

local Exec = require(script.Parent.Exec)
local Pull = require(script.Parent.Pull)
local Push = require(script.Parent.Push)

local Commands = {}

local function studioVersion(): string?
	local ok, result = pcall(function()
		return (version :: any)()
	end)
	return if ok and type(result) == "string" then result else nil
end

local function summarize(kind: string, result: any): string
	if not result.ok then
		return `{kind} failed: {result.error}`
	elseif kind == "pull" then
		local prefix = if result.dryRun then "pull (dry run)" else "pull"
		return `{prefix}: {result.created} created, {result.updated} updated, {result.removed} removed`
	elseif kind == "push" then
		return `push: exported {#result.targets} instance(s)`
	elseif kind == "exec" then
		return `exec: ran in {result.durationMs} ms`
	end
	return kind
end

function Commands.run(command: any): any
	local kind = command.kind
	local ok, result = xpcall(function()
		if kind == "ping" then
			return { ok = true, studioVersion = studioVersion() }
		elseif kind == "pull" then
			return Pull.run(command)
		elseif kind == "push" then
			return Push.run(command)
		elseif kind == "exec" then
			return Exec.run(command)
		end
		return { ok = false, error = `this plugin does not know the command "{kind}"; update it with \`wormhole plugin install\`` }
	end, debug.traceback)

	if not ok then
		result = { ok = false, error = tostring(result) }
	end
	if kind ~= "ping" then
		print(`[Wormhole] {summarize(kind, result)}`)
		for _, warning in result.warnings or {} do
			warn(`[Wormhole] {warning}`)
		end
	end
	return result
end

return Commands
