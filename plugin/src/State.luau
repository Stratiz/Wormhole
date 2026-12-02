--[[
	What the plugin remembers between commands. Kept in memory only: it resets
	when Studio restarts or the plugin reloads, and the CLI then treats what
	Studio holds as unknown.
]]

return {
	-- The project (and git state) Studio was last synced with:
	-- { project, branch, commit, kind = "pull" | "push", at }.
	lastSync = nil :: any,
}
