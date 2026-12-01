--[[
	Base64 for model data. Uses EncodingService when Studio has it and falls
	back to a buffer-based implementation otherwise.
]]

local Services = require(script.Parent.Services)

local ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local PAD = string.byte("=")

local encodeTable = buffer.create(64)
local decodeTable = table.create(256, -1)
for index = 1, 64 do
	local byte = string.byte(ALPHABET, index)
	buffer.writeu8(encodeTable, index - 1, byte)
	decodeTable[byte + 1] = index - 1
end

local Base64 = {}

function Base64.encode(input: buffer): string
	local encoding = Services.EncodingService :: any
	if encoding then
		local ok, output = pcall(encoding.Base64Encode, encoding, input)
		if ok and typeof(output) == "buffer" then
			return buffer.tostring(output)
		end
	end

	local length = buffer.len(input)
	local output = buffer.create(math.ceil(length / 3) * 4)
	local out = 0
	local index = 0
	while index + 2 < length do
		local chunk = bit32.bor(
			bit32.lshift(buffer.readu8(input, index), 16),
			bit32.lshift(buffer.readu8(input, index + 1), 8),
			buffer.readu8(input, index + 2)
		)
		buffer.writeu8(output, out, buffer.readu8(encodeTable, bit32.extract(chunk, 18, 6)))
		buffer.writeu8(output, out + 1, buffer.readu8(encodeTable, bit32.extract(chunk, 12, 6)))
		buffer.writeu8(output, out + 2, buffer.readu8(encodeTable, bit32.extract(chunk, 6, 6)))
		buffer.writeu8(output, out + 3, buffer.readu8(encodeTable, bit32.extract(chunk, 0, 6)))
		index += 3
		out += 4
	end
	local remaining = length - index
	if remaining > 0 then
		local chunk = bit32.lshift(buffer.readu8(input, index), 16)
		if remaining == 2 then
			chunk = bit32.bor(chunk, bit32.lshift(buffer.readu8(input, index + 1), 8))
		end
		buffer.writeu8(output, out, buffer.readu8(encodeTable, bit32.extract(chunk, 18, 6)))
		buffer.writeu8(output, out + 1, buffer.readu8(encodeTable, bit32.extract(chunk, 12, 6)))
		buffer.writeu8(output, out + 2, if remaining == 2 then buffer.readu8(encodeTable, bit32.extract(chunk, 6, 6)) else PAD)
		buffer.writeu8(output, out + 3, PAD)
	end
	return buffer.tostring(output)
end

function Base64.decode(text: string): buffer
	local encoding = Services.EncodingService :: any
	if encoding then
		local ok, output = pcall(encoding.Base64Decode, encoding, buffer.fromstring(text))
		if ok and typeof(output) == "buffer" then
			return output
		end
	end

	local input = buffer.fromstring(text)
	local length = buffer.len(input)
	local output = buffer.create(math.floor(length * 3 / 4) + 3)
	local out = 0
	local accumulator = 0
	local bits = 0
	for index = 0, length - 1 do
		local value = decodeTable[buffer.readu8(input, index) + 1]
		if value >= 0 then
			accumulator = bit32.bor(bit32.lshift(accumulator, 6), value)
			bits += 6
			if bits >= 8 then
				bits -= 8
				buffer.writeu8(output, out, bit32.extract(accumulator, bits, 8))
				out += 1
				accumulator = if bits > 0 then bit32.extract(accumulator, 0, bits) else 0
			end
		end
	end
	local result = buffer.create(out)
	buffer.copy(result, 0, output, 0, out)
	return result
end

return Base64
