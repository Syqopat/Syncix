--!strict
-- StudioTools
-- What `syncix run`, `syncix play`, `syncix output` and `syncix selection` ask Studio for,
-- answered through the plugin bridge under Syncix's own ids.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local HttpService = game:GetService("HttpService")
local LogService = game:GetService("LogService")
local Selection = game:GetService("Selection")

local StudioTools = {}

StudioTools.RUN = "syncix.run"
StudioTools.OUTPUT = "syncix.output"
StudioTools.SELECTION = "syncix.selection"
StudioTools.PLAY = "syncix.play"
StudioTools.CENSUS = "syncix.census"

-- The key a playtest started by `syncix play` carries in its test arguments.
StudioTools.PLAY_KEY = "syncix_play"

-- Everything before the user's code stays on the first line, so line N of the code is
-- line N + 1 of the module and errors can be told back with the user's numbers.
local PRELUDE = table.concat({
	"local __syncixOut = {}",
	"local function __syncixText(...) local n = select('#', ...) local parts = table.create(n) for i = 1, n do parts[i] = tostring((select(i, ...))) end return table.concat(parts, ' ') end",
	"local print = function(...) table.insert(__syncixOut, __syncixText(...)) end",
	"local warn = function(...) table.insert(__syncixOut, 'warning: ' .. __syncixText(...)) end",
	"return { out = __syncixOut, run = function(...)",
}, "; ")
local POSTLUDE = "\nend }"
local MODULE_NAME = "SyncixRun"

local MESSAGE_TYPES = {
	[Enum.MessageType.MessageOutput] = "output",
	[Enum.MessageType.MessageInfo] = "info",
	[Enum.MessageType.MessageWarning] = "warning",
	[Enum.MessageType.MessageError] = "error",
}

--- The user's line numbers in a message about the wrapped module.
local function userLines(message: string): string
	return (
		string.gsub(message, MODULE_NAME .. ":(%d+)", function(line)
			return "line " .. tostring(math.max(1, (tonumber(line) :: number) - 1))
		end)
	)
end

--- A value as JSON can carry it: instances by path, tables as they are when they encode.
local function describe(value: any): any
	local kind = typeof(value)
	if kind == "Instance" then
		return value:GetFullName()
	elseif kind == "table" then
		local ok = pcall(HttpService.JSONEncode, HttpService, value)
		return if ok then value else tostring(value)
	elseif kind == "number" or kind == "string" or kind == "boolean" or kind == "nil" then
		return value
	end
	return tostring(value)
end

--- Runs Luau in the edit session. `input` is { code }. print and warn in the code are
--- collected; the code's return values come back. Everything it changes is one undo step.
function StudioTools.Run(input: any, holder: Instance): any
	local code = input.code
	if type(code) ~= "string" or code == "" then
		error("code is missing", 0)
	end
	local module = Instance.new("ModuleScript")
	module.Name = MODULE_NAME
	module.Source = PRELUDE .. "\n" .. code .. POSTLUDE
	module.Parent = holder

	local loadErrors = {}
	local listener = LogService.MessageOut:Connect(function(message, messageType)
		if messageType == Enum.MessageType.MessageError and string.find(message, MODULE_NAME, 1, true) then
			table.insert(loadErrors, userLines(message))
		end
	end)
	local loaded, wrapped = pcall(require, module)
	task.wait()
	listener:Disconnect()
	module:Destroy()
	if not loaded then
		error(if #loadErrors > 0 then table.concat(loadErrors, "\n") else tostring(wrapped), 0)
	end

	local recording = ChangeHistoryService:TryBeginRecording("Syncix run", "Syncix run")
	local results = table.pack(xpcall(wrapped.run, function(message)
		return userLines(debug.traceback(tostring(message), 2))
	end))
	if recording then
		ChangeHistoryService:FinishRecording(recording, Enum.FinishRecordingOperation.Commit)
	end

	local answer: { [string]: any } = { output = wrapped.out }
	if results[1] then
		local returned = {}
		for i = 2, results.n do
			returned[i - 1] = describe(results[i])
		end
		answer.returned = returned
	else
		answer.error = results[2]
	end
	return answer
end

--- The Output window's lines, oldest first. `input` is { since, limit }: only lines
--- after the `since` timestamp, and at most `limit` of the newest.
function StudioTools.Output(input: any): any
	local since = tonumber(input.since) or 0
	local limit = tonumber(input.limit) or 200
	local lines = {}
	for _, entry in ipairs(LogService:GetLogHistory()) do
		if entry.timestamp > since then
			table.insert(lines, {
				time = entry.timestamp,
				kind = MESSAGE_TYPES[entry.messageType] or "output",
				text = entry.message,
			})
		end
	end
	local first = math.max(1, #lines - limit + 1)
	return { lines = table.move(lines, first, #lines, 1, {}), now = os.time() }
end

--- What is selected in Studio, with each object's Syncix id when it is synced.
function StudioTools.Selection(identify: (Instance) -> string?): any
	local selected = {}
	for _, object in ipairs(Selection:Get()) do
		table.insert(selected, {
			id = identify(object),
			name = object.Name,
			class = object.ClassName,
			path = object:GetFullName(),
		})
	end
	return { selected = selected }
end

--- Starts a playtest, waits for it to end and returns what it printed. `input` is
--- { mode = "run" | "play", seconds }. The test session's own copy of this plugin ends
--- the test after `seconds` (see StudioTools.ServeTest).
function StudioTools.Play(input: any): any
	local StudioTestService = game:GetService("StudioTestService") :: any
	local seconds = math.clamp(tonumber(input.seconds) or 10, 1, 600)
	local started = os.time()
	local args = { [StudioTools.PLAY_KEY] = { seconds = seconds, started = started } }
	local ok, result = pcall(function()
		if input.mode == "play" then
			return StudioTestService:ExecutePlayModeAsync(args)
		end
		return StudioTestService:ExecuteRunModeAsync(args)
	end)
	if not ok then
		error("Studio could not start the test: " .. tostring(result), 0)
	end
	if type(result) ~= "table" then
		result = { ended = "by Studio or the user", lines = {} }
	end
	result.seconds = seconds
	return result
end

--- In a playtest's server: ends a test `syncix play` started once its time is up,
--- handing back the lines it printed. Does nothing in any other test.
function StudioTools.ServeTest()
	local StudioTestService = game:GetService("StudioTestService") :: any
	local ok, args = pcall(function()
		return StudioTestService:GetTestArgs()
	end)
	local play = ok and type(args) == "table" and args[StudioTools.PLAY_KEY]
	if not play then
		return
	end
	task.delay(tonumber(play.seconds) or 10, function()
		local since = (tonumber(play.started) or 0) - 1
		local lines = StudioTools.Output({ since = since, limit = 1000 }).lines
		StudioTestService:EndTest({ ended = "after the time asked for", lines = lines })
	end)
end

return StudioTools
