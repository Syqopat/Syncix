--!strict
-- AssetInsert
-- Puts an asset `syncix import` uploaded into the place. Called through the plugin bridge
-- as "syncix.insert_asset". What it creates is an ordinary Studio edit: the observer
-- sends it to the core and the disk like any other.

local ChangeHistoryService = game:GetService("ChangeHistoryService")
local InsertService = game:GetService("InsertService")

local AssetInsert = {}

AssetInsert.ID = "syncix.insert_asset"

local function load(assetId: number): Instance
	local ok, loaded = pcall(function()
		return InsertService:LoadAsset(assetId)
	end)
	if ok and loaded then
		return loaded
	end
	local fallbackOk, objects = pcall(function()
		return (game :: any):GetObjects("rbxassetid://" .. assetId)
	end)
	if fallbackOk and objects and objects[1] then
		local holder = Instance.new("Model")
		for _, object in ipairs(objects) do
			object.Parent = holder
		end
		return holder
	end
	error("Studio could not load asset " .. assetId .. ": " .. tostring(loaded), 0)
end

local function image(assetId: number, name: string, parent: Instance): Instance
	local texture = "rbxassetid://" .. assetId
	local ok, loaded = pcall(load, assetId)
	if ok then
		local decal = (loaded :: Instance):FindFirstChildWhichIsA("Decal", true)
		if decal then
			texture = (decal :: Decal).Texture
		end
		(loaded :: Instance):Destroy()
	end
	local created: Instance
	if parent:IsA("GuiBase2d") then
		local label = Instance.new("ImageLabel")
		label.Image = texture
		label.Size = UDim2.fromOffset(200, 200)
		label.BackgroundTransparency = 1
		created = label
	else
		local decal = Instance.new("Decal")
		decal.Texture = texture
		created = decal
	end
	created.Name = name
	created.Parent = parent
	return created
end

local function model(assetId: number, name: string, parent: Instance): Instance
	local loaded = load(assetId)
	local roots = loaded:GetChildren()
	local created: Instance = loaded
	if #roots == 1 then
		created = roots[1]
		created.Parent = nil
		loaded:Destroy()
	end
	created.Name = name
	created.Parent = parent
	return created
end

local function countParts(root: Instance): number
	local count = if root:IsA("BasePart") then 1 else 0
	for _, descendant in ipairs(root:GetDescendants()) do
		if descendant:IsA("BasePart") then
			count += 1
		end
	end
	return count
end

--- `input` is { asset_id, kind = "image" | "model", name, parent_id }. `find` maps a
--- Syncix identity to its instance. Raises with a message the caller can show.
function AssetInsert.Run(input: any, find: (string) -> Instance?): any
	local assetId = tonumber(input.asset_id)
	if not assetId then
		error("asset_id must be a number", 0)
	end
	local parent = find(tostring(input.parent_id))
	if not parent then
		error("the parent is not in this place", 0)
	end
	local name = if type(input.name) == "string" and input.name ~= "" then input.name else "Imported"

	local recording = ChangeHistoryService:TryBeginRecording("Syncix import", "Syncix import")
	local ok, created = pcall(function()
		if input.kind == "image" then
			return image(assetId, name, parent :: Instance)
		elseif input.kind == "model" then
			return model(assetId, name, parent :: Instance)
		end
		error("unknown kind " .. tostring(input.kind), 0)
	end)
	if recording then
		ChangeHistoryService:FinishRecording(
			recording,
			if ok then Enum.FinishRecordingOperation.Commit else Enum.FinishRecordingOperation.Cancel
		)
	end
	if not ok then
		error(created, 0)
	end
	return {
		class = created.ClassName,
		path = created:GetFullName(),
		parts = countParts(created),
	}
end

return AssetInsert
