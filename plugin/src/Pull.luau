--[[
	Applies an instance tree sent by the CLI to the open place.

	Instances are matched by name (preferring the same class), updated in place
	when possible and recreated when their class changed. Under nodes that do
	not ignore unknown instances, Studio children missing from the tree are
	destroyed, so the place mirrors the files. The whole pull is one undo step.
]]

local Services = require(script.Parent.Services)
local Values = require(script.Parent.Values)
local Scripts = require(script.Parent.Scripts)
local Tree = require(script.Parent.Tree)
local Base64 = require(script.Parent.Base64)
local ModelCache = require(script.Parent.ModelCache)
local State = require(script.Parent.State)

local MAX_CHANGES = 500

-- Never destroyed by a pull even when unmapped.
local PROTECTED = {
	Terrain = true,
	Camera = true,
}

type Node = {
	name: string,
	className: string,
	source: string?,
	properties: { [string]: any }?,
	attributes: { [string]: any }?,
	tags: { string }?,
	children: { Node }?,
	model: string?,
	modelHash: string?,
	ignoreUnknownInstances: boolean?,
}

type Context = {
	dryRun: boolean,
	created: number,
	updated: number,
	removed: number,
	unchanged: number,
	changes: { { kind: string, path: string, className: string } },
	warnings: { string },
	-- Properties Studio doesn't let plugins set, as "Path.Property".
	inaccessible: { string },
	-- Models to reload even if the cache says they're current, because their
	-- Studio content no longer matches what was loaded (keyed by path).
	reload: { [string]: boolean },
	reloadAll: boolean,
}

local Pull = {}

local function record(ctx: Context, kind: string, path: string, className: string)
	if #ctx.changes < MAX_CHANGES then
		table.insert(ctx.changes, { kind = kind, path = path, className = className })
	end
end

local function countSubtree(node: Node): number
	local count = 1
	for _, child in node.children or {} do
		count += countSubtree(child)
	end
	return count
end

--- Applies properties, attributes, tags and source. Returns true when anything changed.
local function applyValues(ctx: Context, instance: Instance, node: Node, path: string, dryRun: boolean): boolean
	local changed = false

	if node.source ~= nil and Scripts.isScript(instance) then
		if Scripts.getSource(instance) ~= node.source then
			changed = true
			if not dryRun then
				Scripts.setSource(instance, node.source)
			end
		end
	end

	for name, value in node.properties or {} do
		local ok, result = pcall(Values.setProperty, instance, name, value, dryRun)
		if not ok then
			table.insert(ctx.warnings, `{path}: could not set {name}: {result}`)
		elseif result == "changed" then
			changed = true
		elseif result == "inaccessible" then
			local label = `{path}.{name}`
			if not table.find(ctx.inaccessible, label) then
				table.insert(ctx.inaccessible, label)
			end
		end
	end

	for name, value in node.attributes or {} do
		local ok, decoded = pcall(Values.decodeAttribute, value)
		if not ok then
			table.insert(ctx.warnings, `{path}: could not set attribute {name}: {decoded}`)
		elseif instance:GetAttribute(name) ~= decoded then
			changed = true
			if not dryRun then
				instance:SetAttribute(name, decoded)
			end
		end
	end

	for _, tag in node.tags or {} do
		if not instance:HasTag(tag) then
			changed = true
			if not dryRun then
				instance:AddTag(tag)
			end
		end
	end

	return changed
end

local function loadModel(ctx: Context, node: Node, path: string): Instance?
	local serialization = Services.SerializationService :: any
	if not serialization then
		table.insert(ctx.warnings, `{path}: this Studio version cannot load models (no SerializationService)`)
		return nil
	end
	local ok, result = pcall(function()
		return serialization:DeserializeInstancesAsync(Base64.decode(node.model :: string))
	end)
	if not ok then
		table.insert(ctx.warnings, `{path}: could not load model: {result}`)
		return nil
	end
	local instances = result :: { Instance }
	if #instances ~= 1 then
		table.insert(ctx.warnings, `{path}: model files must contain exactly one top-level instance (found {#instances})`)
		for index = 2, #instances do
			instances[index]:Destroy()
		end
		if #instances == 0 then
			return nil
		end
	end
	local instance = instances[1]
	instance.Name = node.name
	if node.modelHash then
		ModelCache.set(instance, node.modelHash)
	end
	return instance
end

--- Builds a detached copy of `node` (not used in dry runs).
local function build(ctx: Context, node: Node, path: string): Instance?
	if node.model then
		return loadModel(ctx, node, path)
	end
	local ok, instance = pcall(Instance.new, node.className)
	if not ok then
		table.insert(ctx.warnings, `{path}: cannot create a {node.className}: {instance}`)
		return nil
	end
	instance.Name = node.name
	applyValues(ctx, instance, node, path, false)
	for _, childNode in node.children or {} do
		local child = build(ctx, childNode, `{path}/{childNode.name}`)
		if child then
			child.Parent = instance
		end
	end
	return instance
end

local apply: (ctx: Context, parent: Instance, existing: Instance?, node: Node, path: string) -> ()

local function applyChildren(ctx: Context, instance: Instance, node: Node, path: string)
	local existingChildren = instance:GetChildren()
	local byName: { [string]: { Instance } } = {}
	for _, child in existingChildren do
		local list = byName[child.Name]
		if list then
			table.insert(list, child)
		else
			byName[child.Name] = { child }
		end
	end

	local used: { [Instance]: boolean } = {}
	for _, childNode in node.children or {} do
		local match = nil
		local candidates = byName[childNode.name]
		if candidates then
			for _, candidate in candidates do
				if not used[candidate] and candidate.ClassName == childNode.className then
					match = candidate
					break
				end
			end
			if not match then
				for _, candidate in candidates do
					if not used[candidate] then
						match = candidate
						break
					end
				end
			end
		end
		if match then
			used[match] = true
		end
		apply(ctx, instance, match, childNode, `{path}/{childNode.name}`)
	end

	if node.ignoreUnknownInstances then
		return
	end
	for _, child in existingChildren do
		if not used[child] and child.Archivable and not PROTECTED[child.ClassName] then
			ctx.removed += 1
			record(ctx, "-", `{path}/{child.Name}`, child.ClassName)
			if not ctx.dryRun then
				pcall(child.Destroy, child)
			end
		end
	end
end

local function applyModel(ctx: Context, parent: Instance, existing: Instance?, node: Node, path: string)
	local trusted = not ctx.reloadAll and not ctx.reload[path]
	if existing and node.modelHash and trusted and ModelCache.get(existing) == node.modelHash then
		ctx.unchanged += 1
		return
	end
	if existing then
		ctx.updated += 1
	else
		ctx.created += 1
	end
	record(ctx, if existing then "~" else "+", path, node.className)
	if ctx.dryRun then
		return
	end
	local instance = loadModel(ctx, node, path)
	if instance then
		instance.Parent = parent
		if existing then
			existing:Destroy()
		end
		if node.modelHash then
			ModelCache.set(instance, node.modelHash)
		end
	end
end

apply = function(ctx: Context, parent: Instance, existing: Instance?, node: Node, path: string)
	if node.model then
		applyModel(ctx, parent, existing, node, path)
		return
	end

	if existing == nil then
		ctx.created += countSubtree(node)
		record(ctx, "+", path, node.className)
		if not ctx.dryRun then
			local instance = build(ctx, node, path)
			if instance then
				instance.Parent = parent
			end
		end
		return
	end

	local instance = existing :: Instance
	local changed = false
	if instance.ClassName ~= node.className then
		changed = true
		if not ctx.dryRun then
			local ok, replacement = pcall(Instance.new, node.className)
			if not ok then
				table.insert(ctx.warnings, `{path}: cannot create a {node.className}: {replacement}`)
				return
			end
			replacement.Name = node.name
			for _, child in instance:GetChildren() do
				child.Parent = replacement
			end
			replacement.Parent = instance.Parent
			instance:Destroy()
			instance = replacement
		end
	end

	if instance.ClassName == node.className then
		if applyValues(ctx, instance, node, path, ctx.dryRun) then
			changed = true
		end
	end

	if changed then
		ctx.updated += 1
		record(ctx, "~", path, node.className)
	else
		ctx.unchanged += 1
	end

	applyChildren(ctx, instance, node, path)
end

local function applyTarget(ctx: Context, target: { path: { string }, node: Node })
	local path = target.path
	local node = target.node
	local display = Tree.join(path)

	if #path == 1 then
		local service = Tree.service(path[1], node.className)
		if not service then
			table.insert(ctx.warnings, `{display}: there is no {node.className} service to pull into`)
			return
		end
		if service.ClassName ~= node.className then
			table.insert(ctx.warnings, `{display}: the project says {node.className} but Studio has a {service.ClassName}; skipped`)
			return
		end
		apply(ctx, game, service, node, display)
		return
	end

	local parentPath = table.move(path, 1, #path - 1, 1, {})
	local parent = Tree.resolve(parentPath)
	if not parent then
		error(`{Tree.join(parentPath)} does not exist in Studio yet; pull the whole project first`)
	end
	apply(ctx, parent, Tree.child(parent, path[#path], node.className), node, display)
end

function Pull.run(command: any): any
	local ctx: Context = {
		dryRun = command.dryRun == true,
		created = 0,
		updated = 0,
		removed = 0,
		unchanged = 0,
		changes = {},
		warnings = {},
		inaccessible = {},
		reload = {},
		reloadAll = command.reloadModels == true,
	}
	for _, path in command.reload or {} do
		ctx.reload[Tree.join(path)] = true
	end

	local history = Services.ChangeHistoryService :: any
	local recording = nil
	if history and not ctx.dryRun then
		local ok, id = pcall(history.TryBeginRecording, history, "Wormhole pull")
		recording = if ok then id else nil
	end

	local ok, err = pcall(function()
		for _, target in command.targets or {} do
			applyTarget(ctx, target)
		end
	end)

	if recording then
		local operation = if ok then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel
		pcall(history.FinishRecording, history, recording, operation)
	end
	if ok and not ctx.dryRun and type(command.source) == "table" then
		State.lastSync = command.source
	end

	return {
		ok = ok,
		error = if ok then nil else tostring(err),
		dryRun = ctx.dryRun,
		created = ctx.created,
		updated = ctx.updated,
		removed = ctx.removed,
		unchanged = ctx.unchanged,
		changes = ctx.changes,
		warnings = ctx.warnings,
		inaccessible = ctx.inaccessible,
	}
end

return Pull
