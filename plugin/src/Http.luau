--[[
	Minimal JSON-over-HTTP helper for talking to the CLI on localhost.
]]

local Services = require(script.Parent.Services)

local Http = {}

--- POSTs `body` as JSON. Returns (true, decoded response) or (false, error message, isConnectionError).
function Http.post(url: string, body: any): (boolean, any, boolean?)
	local httpService = Services.HttpService :: any
	local encodedOk, encoded = pcall(httpService.JSONEncode, httpService, body)
	if not encodedOk then
		return false, `could not encode request: {encoded}`, false
	end
	local ok, response = pcall(httpService.RequestAsync, httpService, {
		Url = url,
		Method = "POST",
		Headers = { ["X-Wormhole"] = "1" },
		Body = encoded,
	})
	if not ok then
		local message = tostring(response)
		local lower = string.lower(message)
		local connection = string.find(lower, "connect", 1, true) ~= nil
			or string.find(lower, "refused", 1, true) ~= nil
			or string.find(lower, "timed out", 1, true) ~= nil
			or string.find(lower, "timeout", 1, true) ~= nil
		return false, message, connection
	end
	if not response.Success then
		return false, `HTTP {response.StatusCode}: {response.Body}`, false
	end
	local decodedOk, decoded = pcall(httpService.JSONDecode, httpService, response.Body)
	if not decodedOk then
		return false, `invalid JSON from the CLI: {decoded}`, false
	end
	return true, decoded, false
end

return Http
