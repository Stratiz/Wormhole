--[[
	Converts between Rojo's JSON property format and Roblox values.

	Values may be explicit (`{"Vector3": [1, 2, 3]}`) or implicit (`[1, 2, 3]`).
	Implicit values are resolved using the type of the property's current value,
	which Studio knows exactly, so no reflection database is needed.
]]

local Values = {}

local function enumItem(enumType: any, value: any): EnumItem?
	if type(value) == "string" then
		local ok, item = pcall(function()
			return enumType[value]
		end)
		if ok and item then
			return item
		end
	end
	for _, item in enumType:GetEnumItems() do
		if item.Value == value or item.Name == value then
			return item
		end
	end
	return nil
end

local function namedEnum(name: string): any
	local ok, enum = pcall(function()
		return (Enum :: any)[name]
	end)
	return if ok then enum else nil
end

local function cframe(value: any): CFrame
	local p = value.position
	local o = value.orientation
	return CFrame.new(p[1], p[2], p[3], o[1][1], o[1][2], o[1][3], o[2][1], o[2][2], o[2][3], o[3][1], o[3][2], o[3][3])
end

local function numberSequence(value: any): NumberSequence
	local keypoints = {}
	for _, keypoint in value.keypoints or value do
		table.insert(keypoints, NumberSequenceKeypoint.new(keypoint.time, keypoint.value, keypoint.envelope or 0))
	end
	return NumberSequence.new(keypoints)
end

local function colorSequence(value: any): ColorSequence
	local keypoints = {}
	for _, keypoint in value.keypoints or value do
		local c = keypoint.color
		table.insert(keypoints, ColorSequenceKeypoint.new(keypoint.time, Color3.new(c[1], c[2], c[3])))
	end
	return ColorSequence.new(keypoints)
end

local function font(value: any): Font
	local weight = namedEnum("FontWeight")
	local style = namedEnum("FontStyle")
	return Font.new(
		value.family,
		if value.weight and weight then enumItem(weight, value.weight) else nil,
		if value.style and style then enumItem(style, value.style) else nil
	)
end

local function physical(value: any): any
	if value == "Default" or value == nil then
		return nil
	end
	return PhysicalProperties.new(
		value.density,
		value.friction,
		value.elasticity,
		value.frictionWeight or 1,
		value.elasticityWeight or 1
	)
end

local function content(value: any): any
	local ok, result = pcall(function()
		return (Content :: any).fromUri(value)
	end)
	if ok then
		return result
	end
	return value
end

-- Explicit type name -> decoder. `context` is the property's current value.
local EXPLICIT: { [string]: (value: any, context: any) -> any } = {
	String = function(v)
		return v
	end,
	Bool = function(v)
		return v
	end,
	Float32 = function(v)
		return v
	end,
	Float64 = function(v)
		return v
	end,
	Int32 = function(v)
		return v
	end,
	Int64 = function(v)
		return v
	end,
	BinaryString = function(v)
		return v
	end,
	Vector2 = function(v)
		return Vector2.new(v[1], v[2])
	end,
	Vector3 = function(v)
		return Vector3.new(v[1], v[2], v[3])
	end,
	Vector2int16 = function(v)
		return Vector2int16.new(v[1], v[2])
	end,
	Vector3int16 = function(v)
		return Vector3int16.new(v[1], v[2], v[3])
	end,
	Color3 = function(v)
		return Color3.new(v[1], v[2], v[3])
	end,
	Color3uint8 = function(v)
		return Color3.fromRGB(v[1], v[2], v[3])
	end,
	UDim = function(v)
		return UDim.new(v[1], v[2])
	end,
	UDim2 = function(v)
		return UDim2.new(v[1][1], v[1][2], v[2][1], v[2][2])
	end,
	CFrame = cframe,
	BrickColor = function(v)
		return BrickColor.new(v)
	end,
	NumberRange = function(v)
		return NumberRange.new(v[1], v[2])
	end,
	NumberSequence = numberSequence,
	ColorSequence = colorSequence,
	Rect = function(v)
		return Rect.new(v[1][1], v[1][2], v[2][1], v[2][2])
	end,
	Font = font,
	PhysicalProperties = physical,
	Content = content,
	ContentId = function(v)
		return v
	end,
	Enum = function(v, context)
		if typeof(context) == "EnumItem" then
			return enumItem(context.EnumType, v)
		end
		error("cannot resolve an Enum value without the property's enum type")
	end,
	EnumItem = function(v)
		local enum = namedEnum(v.type)
		if not enum then
			error(`unknown enum {v.type}`)
		end
		return enumItem(enum, v.value)
	end,
}

-- Property type (typeof of the current value) -> implicit decoder.
local IMPLICIT: { [string]: (value: any, context: any) -> any } = {
	string = function(v)
		return v
	end,
	number = function(v)
		return v
	end,
	boolean = function(v)
		return v
	end,
	Vector2 = EXPLICIT.Vector2,
	Vector3 = EXPLICIT.Vector3,
	Vector2int16 = EXPLICIT.Vector2int16,
	Vector3int16 = EXPLICIT.Vector3int16,
	Color3 = EXPLICIT.Color3,
	UDim = EXPLICIT.UDim,
	UDim2 = EXPLICIT.UDim2,
	CFrame = cframe,
	BrickColor = EXPLICIT.BrickColor,
	NumberRange = EXPLICIT.NumberRange,
	NumberSequence = numberSequence,
	ColorSequence = colorSequence,
	Rect = EXPLICIT.Rect,
	Font = font,
	PhysicalProperties = physical,
	Content = content,
	EnumItem = function(v, context)
		local item = enumItem(context.EnumType, v)
		if item == nil then
			error(`{v} is not a valid {context.EnumType}`)
		end
		return item
	end,
}

local function explicitType(value: any): string?
	if type(value) ~= "table" then
		return nil
	end
	local key = next(value)
	if key == nil or next(value, key) ~= nil or type(key) ~= "string" then
		return nil
	end
	return if EXPLICIT[key] then key else nil
end

--- Decodes a JSON value for a property whose current value is `current`.
function Values.decode(value: any, current: any): any
	local explicit = explicitType(value)
	if explicit then
		return EXPLICIT[explicit](value[explicit], current)
	end
	local kind = typeof(current)
	local decoder = IMPLICIT[kind]
	if decoder then
		return decoder(value, current)
	end
	if current == nil and type(value) ~= "table" then
		return value
	end
	error("cannot set a " .. kind .. " property from " .. type(value) .. ' data; use an explicit value such as {"Vector3": [0, 0, 0]}')
end

--- Decodes an attribute value. Implicit values may only be strings, numbers and booleans.
function Values.decodeAttribute(value: any): any
	local explicit = explicitType(value)
	if explicit then
		return EXPLICIT[explicit](value[explicit], nil)
	end
	local kind = type(value)
	if kind == "string" or kind == "number" or kind == "boolean" then
		return value
	end
	error("attribute values other than strings, numbers and booleans must be explicit")
end

-- Error messages Studio gives when a plugin may not write a property.
local NOT_ALLOWED = { "lacking capability", "lacking permission", "cannot be written", "cannot write", "not scriptable" }

local function notAllowed(message: string): boolean
	local lower = string.lower(message)
	for _, pattern in NOT_ALLOWED do
		if string.find(lower, pattern, 1, true) then
			return true
		end
	end
	return false
end

-- Properties found to be off-limits to plugins earlier in this session, so
-- dry runs (which never write) can tell too. Keyed by "ClassName.Property".
local offLimits: { [string]: boolean } = {}

--- Sets a property if it differs. Returns "same", "changed", or "inaccessible"
--- when Studio doesn't let plugins see or set it. Errors for anything else.
function Values.setProperty(instance: Instance, name: string, value: any, dryRun: boolean): string
	if name == "Disabled" and type(value) == "boolean" then
		local hasEnabled = pcall(function()
			return (instance :: any).Enabled
		end)
		if hasEnabled then
			name, value = "Enabled", not value
		end
	end
	local key = `{instance.ClassName}.{name}`
	if offLimits[key] then
		return "inaccessible"
	end
	local readable, current = pcall(function()
		return (instance :: any)[name]
	end)
	if not readable then
		-- Hidden from scripts (or misspelled): either way a plugin can't set it.
		return "inaccessible"
	end
	local decoded = Values.decode(value, current)
	if current == decoded then
		return "same"
	end
	if not dryRun then
		local written, problem = pcall(function()
			(instance :: any)[name] = decoded
		end)
		if not written then
			if notAllowed(tostring(problem)) then
				offLimits[key] = true
				return "inaccessible"
			end
			error(problem, 0)
		end
	end
	return "changed"
end

local function round(n: number): number
	-- Keeps float noise (0.30000000000000004) out of files.
	local rounded = tonumber(string.format("%.7g", n)) :: number
	return if math.abs(rounded - n) < 1e-6 then rounded else n
end

--- Encodes an attribute value in Rojo's format. Returns nil for unsupported types.
function Values.encodeAttribute(value: any): any
	local kind = typeof(value)
	if kind == "string" or kind == "boolean" then
		return value
	elseif kind == "number" then
		return value
	elseif kind == "Vector3" then
		return { Vector3 = { round(value.X), round(value.Y), round(value.Z) } }
	elseif kind == "Vector2" then
		return { Vector2 = { round(value.X), round(value.Y) } }
	elseif kind == "Color3" then
		return { Color3 = { round(value.R), round(value.G), round(value.B) } }
	elseif kind == "UDim" then
		return { UDim = { round(value.Scale), value.Offset } }
	elseif kind == "UDim2" then
		return { UDim2 = { { round(value.X.Scale), value.X.Offset }, { round(value.Y.Scale), value.Y.Offset } } }
	elseif kind == "BrickColor" then
		return { BrickColor = value.Number }
	elseif kind == "NumberRange" then
		return { NumberRange = { round(value.Min), round(value.Max) } }
	elseif kind == "Rect" then
		return { Rect = { { round(value.Min.X), round(value.Min.Y) }, { round(value.Max.X), round(value.Max.Y) } } }
	elseif kind == "CFrame" then
		local x, y, z, r00, r01, r02, r10, r11, r12, r20, r21, r22 = value:GetComponents()
		return {
			CFrame = {
				position = { round(x), round(y), round(z) },
				orientation = {
					{ round(r00), round(r01), round(r02) },
					{ round(r10), round(r11), round(r12) },
					{ round(r20), round(r21), round(r22) },
				},
			},
		}
	elseif kind == "NumberSequence" then
		local keypoints = {}
		for _, keypoint in value.Keypoints do
			table.insert(keypoints, { time = round(keypoint.Time), value = round(keypoint.Value), envelope = round(keypoint.Envelope) })
		end
		return { NumberSequence = { keypoints = keypoints } }
	elseif kind == "ColorSequence" then
		local keypoints = {}
		for _, keypoint in value.Keypoints do
			local c = keypoint.Value
			table.insert(keypoints, { time = round(keypoint.Time), color = { round(c.R), round(c.G), round(c.B) } })
		end
		return { ColorSequence = { keypoints = keypoints } }
	elseif kind == "Font" then
		return { Font = { family = value.Family, weight = value.Weight.Name, style = value.Style.Name } }
	elseif kind == "EnumItem" then
		return { EnumItem = { type = tostring(value.EnumType), value = value.Value } }
	end
	return nil
end

--- Encodes all attributes of an instance. Unsupported values are reported in `warnings`.
function Values.encodeAttributes(instance: Instance, path: string, warnings: { string }): { [string]: any }
	local encoded = {}
	for name, value in instance:GetAttributes() do
		local json = Values.encodeAttribute(value)
		if json == nil then
			table.insert(warnings, `{path}: attribute {name} ({typeof(value)}) cannot be saved and was skipped`)
		else
			encoded[name] = json
		end
	end
	return encoded
end

return Values
