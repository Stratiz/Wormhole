--[[
	Finding instances by path.
]]

local Tree = {}

function Tree.join(path: { string }, count: number?): string
	local parts = table.move(path, 1, count or #path, 1, {})
	return if #parts == 0 then "game" else table.concat(parts, "/")
end

--- Finds (or starts) the service a top-level project node refers to.
function Tree.service(name: string, className: string?): Instance?
	local existing = game:FindFirstChild(name)
	if existing then
		return existing
	end
	local ok, service = pcall(game.GetService, game, className or name)
	if ok and service then
		return service
	end
	if className and className ~= name then
		local okByName, byName = pcall(game.GetService, game, name)
		if okByName then
			return byName
		end
	end
	return nil
end

--- Picks the child named `name`, preferring one of `className`.
function Tree.child(parent: Instance, name: string, className: string?): Instance?
	local fallback = nil
	for _, child in parent:GetChildren() do
		if child.Name == name then
			if className == nil or child.ClassName == className then
				return child
			end
			fallback = fallback or child
		end
	end
	return fallback
end

--- Returns the instance at `path` (or nil) and its parent (or nil).
function Tree.resolve(path: { string }): (Instance?, Instance?)
	if #path == 0 then
		return game, nil
	end
	local current: Instance? = game:FindFirstChild(path[1]) or Tree.service(path[1])
	local parent: Instance? = game
	for index = 2, #path do
		if current == nil then
			return nil, nil
		end
		parent = current
		current = Tree.child(current, path[index])
	end
	return current, parent
end

return Tree
