--[[
	Engine services Wormhole uses, in one place so tests can swap them out.
]]

local function optionalService(className: string): Instance?
	local ok, service = pcall(game.GetService, game, className)
	return if ok then service else nil
end

local function placeInfo()
	local function read(property: string, default: any): any
		local ok, value = pcall(function()
			return (game :: any)[property]
		end)
		return if ok and value ~= nil then value else default
	end
	return {
		placeId = read("PlaceId", 0),
		gameId = read("GameId", 0),
		placeName = read("Name", ""),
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
