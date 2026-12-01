--[[
	A stand-in for Roblox Studio, built on Lune's Roblox library.

	It loads the real plugin sources from plugin/src with a sandboxed
	environment, replaces the engine services the plugin uses with shims
	(HttpService over @lune/net, SerializationService over Lune's model
	serializer, ...) and runs the plugin's poll loop against a real
	`wormhole` CLI. Each fake Studio has its own DataModel and session.
]]

local fs = require("@lune/fs")
local luau = require("@lune/luau")
local net = require("@lune/net")
local roblox = require("@lune/roblox")
local serde = require("@lune/serde")
local task = require("@lune/task")

local FakeStudio = {}
FakeStudio.__index = FakeStudio

local guidCounter = 0

local function makeServices(self)
	local http = {
		RequestAsync = function(_, request)
			local response = net.request({
				url = request.Url,
				method = request.Method,
				headers = request.Headers,
				body = request.Body,
			})
			return { Success = response.ok, StatusCode = response.statusCode, Body = response.body }
		end,
		JSONEncode = function(_, value)
			return serde.encode("json", value)
		end,
		JSONDecode = function(_, text)
			return serde.decode("json", text)
		end,
		GenerateGUID = function()
			guidCounter += 1
			return string.format("%08x-fake-%04d", math.random(0, 0x7fffffff), guidCounter)
		end,
	}
	local serialization = {
		SerializeInstancesAsync = function(_, instances)
			return buffer.fromstring(roblox.serializeModel(instances))
		end,
		DeserializeInstancesAsync = function(_, data)
			return roblox.deserializeModel(buffer.tostring(data))
		end,
	}
	local history = {
		TryBeginRecording = function(_, name)
			table.insert(self.history, "begin:" .. name)
			return "recording"
		end,
		FinishRecording = function(_, _id, operation)
			table.insert(self.history, "finish:" .. operation.Name)
		end,
	}
	return {
		placeInfo = function()
			return { placeId = self.placeId, gameId = 0, placeName = self.game.Name }
		end,
		HttpService = http,
		RunService = {
			IsEdit = function()
				return true
			end,
		},
		SerializationService = serialization,
		ScriptEditorService = nil,
		ChangeHistoryService = history,
		EncodingService = nil,
		LogService = {
			MessageOut = {
				Connect = function(_, handler)
					table.insert(self.logHandlers, handler)
					return {
						Disconnect = function()
							local index = table.find(self.logHandlers, handler)
							if index then
								table.remove(self.logHandlers, index)
							end
						end,
					}
				end,
			},
		},
	}
end

function FakeStudio.new(options: {
	pluginDir: string?,
	pluginModel: string?,
	port: number,
	placeName: string?,
	placeId: number?,
	version: string?,
	protocol: number?,
})
	local self = setmetatable({}, FakeStudio)
	self.game = roblox.Instance.new("DataModel")
	self.game.Name = options.placeName or "TestPlace"
	self.placeId = options.placeId or 0
	self.history = {}
	self.logHandlers = {}
	self.output = {}
	self.unloading = {}

	-- Plugin sources come from the built plugin model when given (what
	-- `wormhole plugin install` ships), otherwise from plugin/src.
	local sources = {}
	if options.pluginModel then
		local roots = roblox.deserializeModel(fs.readFile(options.pluginModel))
		sources["init.server"] = roots[1].Source
		for _, module in roots[1]:GetChildren() do
			sources[module.Name] = module.Source
		end
	else
		for _, file in fs.readDir(options.pluginDir) do
			local name = string.match(file, "^(.+)%.luau$")
			if name then
				sources[name] = fs.readFile(options.pluginDir .. "/" .. file)
			end
		end
	end
	sources["Config"] = string.format(
		"return { version = %q, protocol = %d, port = %d }",
		options.version or "test",
		options.protocol or 1,
		options.port
	)

	local root = { Name = "Wormhole", __module = "init.server" }
	for name in sources do
		if name ~= "init.server" then
			root[name] = { Name = name, Parent = root, __module = name }
		end
	end

	local cache = {}
	local services = makeServices(self)
	local fakePlugin = {
		Unloading = {
			Connect = function(_, callback)
				table.insert(self.unloading, callback)
			end,
		},
	}

	local function capture(kind)
		return function(...)
			local parts = {}
			for index = 1, select("#", ...) do
				table.insert(parts, tostring(select(index, ...)))
			end
			local message = table.concat(parts, " ")
			table.insert(self.output, kind .. message)
			-- Like Studio's LogService.MessageOut.
			local messageType = if kind == "WARN "
				then roblox.Enum.MessageType.MessageWarning
				else roblox.Enum.MessageType.MessageOutput
			for _, handler in table.clone(self.logHandlers) do
				handler(message, messageType)
			end
		end
	end

	local requireModule
	local environment
	function environment(scriptRef)
		local env = {
			script = scriptRef,
			require = requireModule,
			game = self.game,
			plugin = fakePlugin,
			task = task,
			print = capture(""),
			warn = capture("WARN "),
			workspace = self.game:GetService("Workspace"),
			-- Studio gives plugins loadstring; Lune's equivalent is luau.load.
			loadstring = function(code, chunkName)
				local name = if chunkName then string.gsub(chunkName, "^=", "") else "loadstring"
				local ok, result = pcall(luau.load, code, { debugName = name, environment = environment(nil) })
				if ok then
					return result
				end
				-- Studio's loadstring returns just the message, without a stack trace.
				return nil, (string.match(tostring(result), "^[^\n]*"))
			end,
		}
		for key, value in roblox do
			env[key] = value
		end
		return env
	end

	requireModule = function(ref)
		local name = ref.__module
		if cache[name] ~= nil then
			return cache[name]
		end
		if name == "Services" then
			cache[name] = services
			return services
		end
		if name == "ModelCache" then
			-- Lune hands out a new userdata per instance access, so instances
			-- cannot be table keys here like they can in Studio. Key by path.
			local byPath = {}
			local function key(instance)
				return instance:GetFullName() .. "|" .. instance.ClassName
			end
			cache[name] = {
				get = function(instance)
					return byPath[key(instance)]
				end,
				set = function(instance, fingerprint)
					byPath[key(instance)] = fingerprint
				end,
			}
			return cache[name]
		end
		local source = sources[name] or error("no plugin module named " .. tostring(name))
		-- Named like Studio names plugin modules, so tracebacks look alike.
		local chunk = luau.load(source, { debugName = "Wormhole." .. name, environment = environment(ref) })
		local result = chunk()
		cache[name] = result
		return result
	end

	self.start = function()
		requireModule(root)
	end
	return self
end

function FakeStudio:stop()
	for _, callback in self.unloading do
		callback()
	end
end

--- Finds an instance by slash-separated path.
function FakeStudio:find(path: string): any
	local current = self.game
	for segment in string.gmatch(path, "[^/]+") do
		if current == nil then
			return nil
		end
		current = current:FindFirstChild(segment)
	end
	return current
end

return FakeStudio
