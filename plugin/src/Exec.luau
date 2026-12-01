--[[
	Runs Luau sent by `wormhole exec` and reports what it printed, what it
	returned and whether it failed.

	Output is captured from LogService while the code runs, so prints from
	modules it requires and from threads it starts are included. The code
	runs with the plugin's permissions in the edit DataModel, and whatever it
	changes in the place is a single undo step.
]]

local Services = require(script.Parent.Services)

local MAX_LINES = 2000
local MAX_CHARS = 1000000

local KINDS = {
	MessageOutput = "output",
	MessageInfo = "info",
	MessageWarning = "warning",
	MessageError = "error",
}

local Exec = {}

--- Formats a returned value for display.
local function describe(value: any): string
	local kind = typeof(value)
	if kind == "string" then
		return value
	elseif kind == "Instance" then
		return value:GetFullName()
	elseif kind == "table" then
		local http = Services.HttpService :: any
		local ok, encoded = pcall(http.JSONEncode, http, value)
		if ok then
			return encoded
		end
	end
	return tostring(value)
end

--- Drops stack frames that belong to Wormhole itself.
local function cleanTraceback(traceback: string): string
	local lines = {}
	for line in string.gmatch(traceback, "[^\n]+") do
		if not string.find(line, "Wormhole", 1, true) then
			table.insert(lines, line)
		end
	end
	return table.concat(lines, "\n")
end

function Exec.run(command: any): any
	local code = command.code
	if type(code) ~= "string" then
		return { ok = false, error = "no code was sent" }
	end
	local compile = (loadstring :: any)
	if type(compile) ~= "function" then
		return { ok = false, error = "loadstring is not available to plugins in this version of Studio" }
	end
	local chunk, compileError = compile(code, command.chunkName or "=exec")
	if not chunk then
		return { ok = false, error = `could not compile: {compileError}` }
	end

	local output = {}
	local characters = 0
	local truncated = false
	local connection = nil
	local logService = Services.LogService :: any
	if logService then
		connection = logService.MessageOut:Connect(function(message: string, messageType: EnumItem)
			if #output >= MAX_LINES or characters >= MAX_CHARS then
				truncated = true
				return
			end
			characters += #message
			table.insert(output, { kind = KINDS[messageType.Name] or "output", text = message })
		end)
	end

	local history = Services.ChangeHistoryService :: any
	local recording = nil
	if history then
		local ok, id = pcall(history.TryBeginRecording, history, "Wormhole exec")
		recording = if ok then id else nil
	end

	local started = os.clock()
	local finished = false
	local succeeded = false
	local results = nil
	local failure = nil
	local thread = task.spawn(function()
		local packed = table.pack(xpcall(chunk, function(err)
			return cleanTraceback(debug.traceback(tostring(err), 2))
		end))
		succeeded = packed[1]
		if succeeded then
			results = table.pack(table.unpack(packed, 2, packed.n))
		else
			failure = packed[2]
		end
		finished = true
	end)

	local limit = tonumber(command.timeout) or 60
	local elapsed = 0
	while not finished and elapsed < limit do
		elapsed += task.wait()
	end
	local timedOut = not finished
	if timedOut then
		pcall(task.cancel, thread)
	end

	-- Let deferred LogService events for the last messages arrive.
	task.wait()
	if connection then
		connection:Disconnect()
	end
	if recording then
		pcall(history.FinishRecording, history, recording, Enum.FinishRecordingOperation.Commit)
	end

	local returns = {}
	if results then
		for index = 1, results.n do
			table.insert(returns, describe(results[index]))
		end
	end

	return {
		ok = finished and succeeded,
		error = if timedOut then `still running after {limit}s, so it was stopped` else failure,
		output = output,
		returns = returns,
		truncated = truncated,
		durationMs = math.floor((os.clock() - started) * 1000),
	}
end

return Exec
