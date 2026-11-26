local HttpService = game:GetService("HttpService")
local RunService = game:GetService("RunService")

-- One source for the version: it has to match the core's major.minor
-- (see Network/Protocol.lua).
local SYNCIX_VERSION = require(script.Network.Protocol).VERSION

local function startSyncix()
    print("[Syncix] Starting Studio runtime (version " .. SYNCIX_VERSION .. ")...")

    local CorePath = script.Core
    local NetworkPath = script.Network
    local ObserverPath = script.Observer
    local ExecutionPath = script.Execution

    local ServiceContainer = require(CorePath.ServiceContainer)
    local RuntimeCache = require(CorePath.RuntimeCache)
    local EchoGuard = require(CorePath.EchoGuard)
    local ActivityLog = require(CorePath.ActivityLog)
    local Metrics = require(CorePath.Metrics)
    local Panel = require(script.Ui.Panel)

    local ConnectionManager = require(NetworkPath.ConnectionManager)
    local BatchQueue = require(NetworkPath.BatchQueue)
    local RetryQueue = require(NetworkPath.RetryQueue)

    local SubscriptionManager = require(ObserverPath.SubscriptionManager)
    local GenericObserver = require(ObserverPath.GenericObserver)
    local SelectionObserver = require(ObserverPath.SelectionObserver)
    local PatchBuilder = require(ObserverPath.PatchBuilder)

    local CommandDispatcher = require(ExecutionPath.CommandDispatcher)
    local PatchExecutor = require(ExecutionPath.PatchExecutor)

    local container = ServiceContainer.new()

    -- The `plugin` global is not reliably available in ModuleScripts.
    -- It is passed explicitly from here for the approval dialog and settings storage.
    -- It is wrapped in a table: ServiceContainer checks service.OnInit when registering,
    -- and looking up a member that does not exist on an Instance throws an error.
    container:Register("Plugin", { ref = plugin })
    container:Register("Version", { value = SYNCIX_VERSION })

    container:Register("RuntimeCache", RuntimeCache.new())
    container:Register("EchoGuard", EchoGuard.new())
    container:Register("ActivityLog", ActivityLog.new())
    container:Register("Metrics", Metrics.new())
    container:Register("RetryQueue", RetryQueue.new())
    container:Register("PatchBuilder", PatchBuilder.new())
    container:Register("PatchExecutor", PatchExecutor.new())
    container:Register("CommandDispatcher", CommandDispatcher.new())
    container:Register("ConnectionManager", ConnectionManager.new())
    container:Register("BatchQueue", BatchQueue.new())
    container:Register("Panel", Panel.new())
    container:Register("SubscriptionManager", SubscriptionManager.new())
    container:Register("GenericObserver", GenericObserver.new())
    container:Register("SelectionObserver", SelectionObserver.new())

    container:StartAll()

    local batchQueue = container:Get("BatchQueue")
    local observer = container:Get("GenericObserver")
    local patchBuilder = container:Get("PatchBuilder")
    local connectionManager = container:Get("ConnectionManager")
    local wasRunning = RunService:IsRunning()
    local settling = false
    RunService.Heartbeat:Connect(function()
        -- A Run test plays in this session: Studio swaps the place's objects when it starts
        -- and puts them back as new objects carrying the old identities when it ends. What
        -- that looks like (every object removed) is held while the test runs and dropped
        -- after it; the copies are taken on and the whole tree goes to the core once.
        local running = RunService:IsRunning()
        if wasRunning and not running then
            settling = true
            task.delay(0.5, function()
                batchQueue:Clear()
                observer:CatchUp()
                connectionManager:Send(patchBuilder:BuildFullTreeSnapshot())
                settling = false
                print("[Syncix] The test ended; the tree was resent.")
            end)
        end
        wasRunning = running
        if not running and not settling then
            batchQueue:Flush()
        end
    end)

    print("[Syncix] All services started and wired up.")
end

-- Run ONLY in the edit session.
--
-- When Play is pressed, this Studio version also runs plugins in the game's SERVER and CLIENT
-- sessions (built-in plugins behave the same
-- way). Those copies have nothing to do: there is no edit tree to sync,
-- and HTTP is off on the client side anyway.
--
-- The gate must be at the VERY TOP. The first attempt put it INSIDE startSyncix, but
-- the HTTP check ran before it: during Play the client session
-- kept printing the "Allow HTTP Requests" warning.
if not RunService:IsEdit() then
    -- The one job here: a test `syncix play` started is ended by its server when time is up.
    if RunService:IsServer() then
        require(script.Execution.StudioTools).ServeTest()
    end
    return
end

if not HttpService.HttpEnabled then
    warn("[Syncix] Please enable Game Settings > Security > Allow HTTP Requests.")
    task.spawn(function()
        while not HttpService.HttpEnabled do
            task.wait(1)
        end
        print("[Syncix] HTTP requests enabled. Starting automatically...")
        startSyncix()
    end)
else
    startSyncix()
end
