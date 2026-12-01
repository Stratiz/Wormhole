--[[
	32-bit FNV-1a plus length. Must match `fingerprint` in src/protocol.rs.
]]

return function(input: buffer): string
	local hash = 0x811c9dc5
	for index = 0, buffer.len(input) - 1 do
		hash = bit32.bxor(hash, buffer.readu8(input, index))
		-- hash * 16777619 mod 2^32, split so the product stays exact in a double.
		hash = (hash * 403 + bit32.lshift(hash, 24)) % 4294967296
	end
	return string.format("%08x-%d", hash, buffer.len(input))
end
