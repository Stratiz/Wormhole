--[[
	Engine services Wormhole uses, in one place so tests can swap them out.
]]

local function optionalService(className: string): Instance?
	local ok, service = pcall(game.GetService, game, className)
	return if ok then service else nil
end

-- Published place names, looked up once per place in the background.
-- game.Name can still say "Place1" for a while after a place opens.
local publishedNames: { [number]: string | false } = {}

local function publishedName(placeId: number): string?
	local cached = publishedNames[placeId]
	if cached ~= nil then
		return cached or nil
	end
	publishedNames[placeId] = false
	task.spawn(function()
		local ok, info = pcall(function()
			return game:GetService("MarketplaceService"):GetProductInfo(placeId)
		end)
		if ok and type(info) == "table" and type(info.Name) == "string" and info.Name ~= "" then
			publishedNames[placeId] = info.Name
		else
			-- Try again later (offline, throttled, ...).
			task.delay(30, function()
				publishedNames[placeId] = nil
			end)
		end
	end)
	return nil
end

local function placeInfo()
	local function read(property: string, default: any): any
		local ok, value = pcall(function()
			return (game :: any)[property]
		end)
		return if ok and value ~= nil then value else default
	end
	local placeId = read("PlaceId", 0)
	return {
		placeId = placeId,
		gameId = read("GameId", 0),
		-- Empty until the published name is known; the CLI then shows the id.
		placeName = if placeId ~= 0 then publishedName(placeId) or "" else read("Name", ""),
	}
end

return {
	placeInfo = placeInfo,
	HttpService = game:GetService("HttpService"),
	RunService = game:GetService("RunService"),
	SerializationService = optionalService("SerializationService"),
	ScriptEditorService = optionalService("ScriptEditorService"),
	ChangeHistoryService = optionalService("ChangeHistoryService"),
	EncodingService = optionalService("EncodingService"),
	LogService = optionalService("LogService"),
}
