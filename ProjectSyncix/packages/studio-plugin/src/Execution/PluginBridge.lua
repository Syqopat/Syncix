--!strict
-- PluginBridge
-- Lets the CLI call other Studio plugins. Each callable plugin keeps a BindableFunction,
-- named with its id, in a folder under StudioService. docs/API.md has the contract.
-- StudioService is not a synced service, so the folder never reaches the tree or the disk.

local HttpService = game:GetService("HttpService")
local Protocol = require(script.Parent.Parent.Network.Protocol)

local FOLDER_NAME = "SyncixPluginBridge"

local PluginBridge = {}

--- Plugins open in any order, so whichever comes first creates the folder.
function PluginBridge.Folder(): Instance
	local service = game:GetService("StudioService")
	local folder = service:FindFirstChild(FOLDER_NAME)
	if not folder then
		folder = Instance.new("Folder")
		folder.Name = FOLDER_NAME
		folder.Parent = service
	end
	return folder :: Instance
end

function PluginBridge.Refuse(data: any, reason: string)
	return { request_id = data.request_id, status = "error", error = reason }
end

local function list(data: any)
	local ids = {}
	for _, child in ipairs(PluginBridge.Folder():GetChildren()) do
		if child:IsA("BindableFunction") then
			table.insert(ids, child.Name)
		end
	end
	table.sort(ids)
	return { request_id = data.request_id, status = "ok", plugins = ids }
end

local function call(data: any)
	local bindable = PluginBridge.Folder():FindFirstChild(data.plugin)
	if not bindable or not bindable:IsA("BindableFunction") then
		return { request_id = data.request_id, status = "no_plugin" }
	end
	local reply = (bindable :: BindableFunction):Invoke(data.input)
	if type(reply) ~= "string" then
		return PluginBridge.Refuse(data, "the plugin did not return JSON text")
	end
	local answer = { request_id = data.request_id, status = "ok", response = reply }
	if #HttpService:JSONEncode(answer) > Protocol.MAX_POST_BYTES then
		return PluginBridge.Refuse(data, "the plugin's answer is too large to send back")
	end
	return answer
end

--- The PLUGIN_RESULT data for one PLUGIN_CALL. May yield for as long as the plugin takes.
function PluginBridge.Handle(data: any)
	local ok, answer = pcall(function()
		if data.action == "list" then
			return list(data)
		end
		return call(data)
	end)
	if ok then
		return answer
	end
	return PluginBridge.Refuse(data, tostring(answer))
end

return PluginBridge
