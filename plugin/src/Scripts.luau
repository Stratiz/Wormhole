--[[
	Reading and writing script sources. Goes through ScriptEditorService when a
	script is open in an editor tab so open editors stay in sync.
]]

local Services = require(script.Parent.Services)

local Scripts = {}

function Scripts.isScript(instance: Instance): boolean
	local className = instance.ClassName
	return className == "Script" or className == "LocalScript" or className == "ModuleScript"
end

function Scripts.getSource(instance: Instance): string
	local editor = Services.ScriptEditorService :: any
	if editor then
		local ok, source = pcall(editor.GetEditorSource, editor, instance)
		if ok and type(source) == "string" then
			return source
		end
	end
	return (instance :: any).Source
end

function Scripts.setSource(instance: Instance, source: string)
	local editor = Services.ScriptEditorService :: any
	if editor then
		local hasDocument, document = pcall(editor.FindScriptDocument, editor, instance)
		if hasDocument and document then
			local ok = pcall(editor.UpdateSourceAsync, editor, instance, function()
				return source
			end)
			if ok then
				return
			end
		end
	end
	(instance :: any).Source = source
end

function Scripts.isDisabled(instance: Instance): boolean
	local ok, enabled = pcall(function()
		return (instance :: any).Enabled
	end)
	if ok and type(enabled) == "boolean" then
		return not enabled
	end
	local okDisabled, disabled = pcall(function()
		return (instance :: any).Disabled
	end)
	return okDisabled and disabled == true
end

return Scripts
