--[[
	Remembers the fingerprint of the model data each model-backed instance was
	last loaded from (or exported as), so pulls can skip unchanged models.
	Weak keys: destroyed instances are forgotten.
]]

local fingerprints: { [Instance]: string } = setmetatable({}, { __mode = "k" }) :: any

local ModelCache = {}

function ModelCache.get(instance: Instance): string?
	return fingerprints[instance]
end

function ModelCache.set(instance: Instance, fingerprint: string)
	fingerprints[instance] = fingerprint
end

return ModelCache
