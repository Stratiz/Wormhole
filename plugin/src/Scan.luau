--[[
	Finds scripts that live outside every folder the project maps to files.
	Push and pull never see them, so leftovers (test scripts dropped into
	Workspace, say) would otherwise go unnoticed.
]]

local Scripts = require(script.Parent.Scripts)
local Tree = require(script.Parent.Tree)

-- Engine and Studio containers, not part of the game.
local SKIP = {
	CoreGui = true,
	CorePackages = true,
	PluginGuiService = true,
	PluginDebugService = true,
	RobloxPluginGuiService = true,
}

local LIMIT = 100

local Scan = {}

local function pathOf(instance: Instance): string
	local parts = {}
	local current: Instance? = instance
	while current and current ~= game do
		table.insert(parts, 1, current.Name)
		current = current.Parent
	end
	return table.concat(parts, "/")
end

--- Returns up to LIMIT unmapped script paths (sorted) and the total count.
--- `mappedRoots` are the instance paths the project maps to files.
function Scan.unmappedScripts(mappedRoots: { { string } }?): ({ string }, number)
	local roots = {}
	for _, path in mappedRoots or {} do
		local instance = Tree.resolve(path)
		if instance then
			table.insert(roots, instance)
		end
	end

	local found = {}
	local count = 0
	for _, service in game:GetChildren() do
		pcall(function()
			if SKIP[service.ClassName] then
				return
			end
			for _, instance in service:GetDescendants() do
				if Scripts.isScript(instance) and instance.Archivable then
					local mapped = false
					for _, root in roots do
						if instance == root or instance:IsDescendantOf(root) then
							mapped = true
							break
						end
					end
					if not mapped then
						count += 1
						if #found < LIMIT then
							table.insert(found, pathOf(instance))
						end
					end
				end
			end
		end)
	end
	table.sort(found)
	return found, count
end

return Scan
