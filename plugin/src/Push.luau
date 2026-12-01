--[[
	Exports instances for the CLI to write to disk.

	Scripts, Folders, childless StringValues and anything the CLI lists in
	`expand` are sent as structured nodes (name, class, source, attributes,
	tags, children). Everything else is sent as an .rbxm model made by
	SerializationService. Children of project containers that the project
	does not map are sent as stubs (name and class only).
]]

local Services = require(script.Parent.Services)
local Values = require(script.Parent.Values)
local Scripts = require(script.Parent.Scripts)
local Tree = require(script.Parent.Tree)
local Base64 = require(script.Parent.Base64)
local Fingerprint = require(script.Parent.Fingerprint)
local ModelCache = require(script.Parent.ModelCache)

local SEPARATOR = "\31"

type Sets = {
	expand: { [string]: boolean },
	containers: { [string]: boolean },
	mapped: { [string]: boolean },
}

local Push = {}

local function toSet(paths: { { string } }?): { [string]: boolean }
	local set = {}
	for _, path in paths or {} do
		set[table.concat(path, SEPARATOR)] = true
	end
	return set
end

local function archivableChildren(instance: Instance): { Instance }
	local children = {}
	for _, child in instance:GetChildren() do
		if child.Archivable then
			table.insert(children, child)
		end
	end
	return children
end

local function exportModel(instance: Instance, path: string): string
	local serialization = Services.SerializationService :: any
	if not serialization then
		error("this Studio version cannot export models (no SerializationService)")
	end
	local ok, bytes = pcall(function()
		return serialization:SerializeInstancesAsync({ instance })
	end)
	if not ok then
		error(`could not export {path}: {bytes}`)
	end
	ModelCache.set(instance, Fingerprint(bytes))
	return Base64.encode(bytes)
end

local function encode(instance: Instance, relative: { string }, sets: Sets, display: string, warnings: { string }): any
	local key = table.concat(relative, SEPARATOR)
	local className = instance.ClassName
	local isScript = Scripts.isScript(instance)
	local children = archivableChildren(instance)
	local structured = sets.expand[key]
		or className == "Folder"
		or isScript
		or (className == "StringValue" and #children == 0)

	if not structured then
		return { name = instance.Name, className = className, model = exportModel(instance, display) }
	end

	local node: { [string]: any } = { name = instance.Name, className = className }
	local properties: { [string]: any } = {}
	if isScript then
		node.source = Scripts.getSource(instance)
		if className ~= "ModuleScript" and Scripts.isDisabled(instance) then
			properties.Disabled = true
		end
		if className == "Script" then
			properties.RunContext = (instance :: any).RunContext.Name
		end
	elseif className == "StringValue" then
		properties.Value = (instance :: any).Value
	end
	if next(properties) then
		node.properties = properties
	end

	local attributes = Values.encodeAttributes(instance, display, warnings)
	if next(attributes) then
		node.attributes = attributes
	end
	local tags = instance:GetTags()
	if #tags > 0 then
		table.sort(tags)
		node.tags = tags
	end

	local isContainer = sets.containers[key]
	local childNodes = {}
	for _, child in children do
		local childRelative = table.clone(relative)
		table.insert(childRelative, child.Name)
		if isContainer and not sets.mapped[table.concat(childRelative, SEPARATOR)] then
			table.insert(childNodes, { name = child.Name, className = child.ClassName, stub = true })
		else
			table.insert(childNodes, encode(child, childRelative, sets, `{display}/{child.Name}`, warnings))
		end
	end
	if #childNodes > 0 then
		node.children = childNodes
	end
	return node
end

function Push.run(command: any): any
	local results = {}
	local warnings = {}
	for _, target in command.targets or {} do
		local instance, parent = Tree.resolve(target.path)
		if instance == nil then
			table.insert(results, { path = target.path, parentExists = parent ~= nil })
		else
			local sets: Sets = {
				expand = toSet(target.expand),
				containers = toSet(target.containers),
				mapped = toSet(target.mapped),
			}
			local ok, node = pcall(encode, instance, {}, sets, Tree.join(target.path), warnings)
			if ok then
				table.insert(results, { path = target.path, node = node })
			else
				table.insert(results, { path = target.path, error = tostring(node) })
			end
		end
	end
	return { ok = true, targets = results, warnings = warnings }
end

return Push
