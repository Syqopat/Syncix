--!modules Execution/PluginBridge
--!nolint
-- The bridge to other Studio plugins: finding them, calling them and what a failure
-- turns into.

print("PluginBridge")

local function plugin(id: string, invoke: (any, string) -> any): any
	local bindable = FakeInstance.new("BindableFunction", id)
	bindable.Invoke = invoke
	FakeInstance.adopt(PluginBridge.Folder(), bindable)
	return bindable
end

it("creates the folder once, under StudioService", function()
	local folder = PluginBridge.Folder()
	expectEqual(folder.Parent, game:GetService("StudioService"))
	expectEqual(PluginBridge.Folder(), folder)
end)

it("lists only callable plugins, sorted", function()
	plugin("zeta", function() return "{}" end)
	plugin("alpha", function() return "{}" end)
	FakeInstance.adopt(PluginBridge.Folder(), FakeInstance.new("Folder", "not-callable"))
	local answer = PluginBridge.Handle({ request_id = "r", action = "list" })
	expectEqual(answer.request_id, "r")
	expectEqual(table.concat(answer.plugins, ","), "alpha,zeta")
end)

it("passes the input and the reply through as text", function()
	plugin("echo", function(_, text) return text end)
	local answer = PluginBridge.Handle({ request_id = "r", action = "call", plugin = "echo", input = '{"a":[]}' })
	expectEqual(answer.status, "ok")
	expectEqual(answer.response, '{"a":[]}')
end)

it("reports a missing plugin", function()
	local answer = PluginBridge.Handle({ request_id = "r", action = "call", plugin = "gone", input = "{}" })
	expectEqual(answer.status, "no_plugin")
	expectEqual(answer.request_id, "r")
end)

it("turns a plugin's error into an answer", function()
	plugin("throws", function() error("boom") end)
	local answer = PluginBridge.Handle({ request_id = "r", action = "call", plugin = "throws", input = "{}" })
	expectEqual(answer.status, "error")
	expect(string.find(answer.error, "boom"), answer.error)
end)

it("refuses a reply that is not text or is too large to send", function()
	plugin("table", function() return {} end)
	plugin("huge", function() return string.rep("x", 200) end)
	expectEqual(PluginBridge.Handle({ action = "call", plugin = "table", input = "{}" }).status, "error")
	expectEqual(PluginBridge.Handle({ action = "call", plugin = "huge", input = "{}" }).status, "error")
end)
