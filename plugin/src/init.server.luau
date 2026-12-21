--[[
	Wormhole Studio plugin.

	There is no UI. While Studio is in Edit mode the plugin quietly polls
	http://localhost:<port>/wormhole/poll. Nothing listens there until you run a
	`wormhole` command; the command answers the next poll with work to do
	(pull files into Studio, export instances, ...), the plugin does it, reports
	back and the command exits. A failed poll is cheap and silent.
]]

local Config = require(script.Config)
local Services = require(script.Services)
local Http = require(script.Http)
local Commands = require(script.Commands)
local ModelCache = require(script.ModelCache)
local State = require(script.State)
local Tree = require(script.Tree)

-- Only the edit DataModel talks to the CLI, never play-test copies.
if not Services.RunService:IsEdit() then
	return
end

local IDLE_DELAY = 1
local RETRY_DELAY = 0.25

-- A host name, not 127.0.0.1: Studio's HttpService refuses raw IP addresses with
-- "Request to private/reserved IP addresses is not allowed".
local baseUrl = `http://localhost:{Config.port}/wormhole/`
local sessionId = Services.HttpService:GenerateGUID(false)
local running = true
local reportedError = false

if plugin then
	plugin.Unloading:Connect(function()
		running = false
	end)
end

local function sessionInfo()
	local place = Services.placeInfo()
	return {
		sessionId = sessionId,
		placeId = place.placeId,
		gameId = place.gameId,
		placeName = place.placeName,
		pluginVersion = Config.version,
		protocol = Config.protocol,
		lastSync = State.lastSync,
	}
end

local function applyReply(reply: any)
	if type(reply) ~= "table" then
		return
	end
	-- A push only syncs what it pushed, so it keeps the last pull's branch
	-- unless Studio's content came from somewhere else until now (a forced
	-- push from another worktree) or from nowhere known.
	local source = reply.source
	if type(source) == "table" and (State.lastSync == nil or State.lastSync.project ~= source.project) then
		State.lastSync = source
	end
	-- After a push the CLI reports the fingerprint of every model file it
	-- wrote or kept, so the next pull knows those instances are up to date.
	if type(reply.modelFingerprints) ~= "table" then
		return
	end
	for _, entry in reply.modelFingerprints do
		local instance = Tree.resolve(entry.path)
		if instance and type(entry.fingerprint) == "string" then
			ModelCache.set(instance, entry.fingerprint)
		end
	end
end

local function sendResult(id: string, result: any)
	result.id = id
	for attempt = 1, 3 do
		local ok, reply = Http.post(baseUrl .. "result", result)
		if ok then
			applyReply(reply)
			return
		end
		local err = reply
		if attempt == 3 then
			warn(`[Wormhole] could not report a result to the CLI: {err}`)
		end
		task.wait(0.2 * attempt)
	end
end

task.spawn(function()
	while running do
		local ok, response, connectionError = Http.post(baseUrl .. "poll", sessionInfo())
		if ok then
			reportedError = false
			local command = type(response) == "table" and response.command
			if type(command) == "table" and type(command.id) == "string" then
				sendResult(command.id, Commands.run(command))
			else
				-- A CLI is listening but chose another session (or is about to pick one).
				task.wait(RETRY_DELAY)
			end
		else
			if not connectionError and not reportedError then
				reportedError = true
				warn(
					`[Wormhole] cannot reach the wormhole CLI: {response}. If Studio asked whether Wormhole may `
						.. "access localhost, allow it (Plugins > Manage Plugins > Wormhole)."
				)
			end
			task.wait(IDLE_DELAY)
		end
	end
end)
