# The core's HTTP API

The core binds `127.0.0.1` only, on the port in `.syncix/port`. While it runs it
serves its own description:

- `http://127.0.0.1:<port>/docs` — the API, to read and to try
- `http://127.0.0.1:<port>/openapi.json` — the same thing as OpenAPI 3

Both are generated from the handlers, so they cannot drift away from the code. What
follows is the part that is worth saying in prose.

## The token

Every call except `/health` carries the project's token:

```
X-Syncix-Token: <the token>
```

The token is 48 hex characters, written by the core to `<project>/.syncix/token`
(mode `0600` where the platform has modes) and generated fresh on every start. Clients
find it like this:

- the CLI and the editor extension read the file;
- the Studio plugin cannot read files, so it takes the token from `/health`.

A WebSocket cannot carry a custom header from every client, so `/rpc` also accepts
`?token=<the token>`.

**Why a token at all, on a local port.** Any web page you had open could reach
`127.0.0.1` and, before this, call `/shutdown` or push changes into your game. The
token stops that, and the core sends **no CORS header at all**, so a browser will not
hand a reply to page scripts even when the request goes through. `/health` is
therefore the only call that answers without a token, and it reports the project's
name, never its path — the path carried the user's account name.

## What a status code means

| Code | Meaning |
|---|---|
| 200 | Here is the answer. |
| 202 | Taken. The core has it; Studio has not applied it yet. |
| 400 | The request itself is wrong (unknown `event_type`, `data` that is not an object). |
| 401 | Missing or wrong token. |
| 404 | No such target. |
| 409 | The target matches more than one object, so Syncix will not guess. |
| 500 | The core could not pass the work on. |

Every failure answers with the same body, so a client never has to parse prose:

```json
{ "error": "not_found", "message": "No instance called \"Ground\"." }
```

## The routes

| Route | What it is for |
|---|---|
| `GET /health` | identity, state, the token, the job pool. No token needed. |
| `GET /sync/poll?batch=N` | the Studio plugin's long poll; waits up to 10 s, up to 64 messages. |
| `POST /sync/push` | everything the plugin sends: tree changes, full syncs, selection, metrics. |
| `GET /rpc` | the editor's WebSocket. |
| `POST /commands` | one change, asked for by the CLI or the editor. |
| `GET /model/tree` | every object, flat: id, name, class, parent. |
| `GET /model/object?target=` | one object with its properties. |
| `GET /model/verify` | orphaned references and the class distribution. |
| `GET /model/sourcemap` | `sourcemap.json`, as luau-lsp reads it. |
| `GET /model/export?target=` | the tree, or one subtree, as Roblox XML. |
| `POST /plugin/call` | call another Studio plugin and wait for its result. |
| `GET /plugin/list?timeout_seconds=` | the plugins that can be called. |
| `POST /core/stop` | end the process. |

Paths say what they act on. The older names (`/object`, `/build`, `/shutdown`) did not
say which part of the system they belonged to, and `/shutdown` took a request from
anyone at all.

## Plugin bridge

Scripts and AI agents can call other Studio plugins through Syncix:

```bash
syncix plugin list
syncix plugin call my-plugin '{"action":"resize","size":512}' --timeout 60
```

`call` prints the plugin's result as JSON on stdout. If Studio is not connected, the
plugin does not exist or fails, or the time runs out (30 s by default), the exit code is
not 0 and the reason goes to stderr.

Over HTTP, `POST /plugin/call` takes
`{"plugin": "my-plugin", "input": <any JSON>, "timeout_seconds": 60}` and answers
`{"result": ...}`.

| Status | Meaning |
|---|---|
| `404` | no such plugin in the bridge |
| `502` | the plugin returned an error or broke the contract |
| `503` | Studio is not connected |
| `504` | no answer in time |

### Making a plugin callable

1. Find `SyncixPluginBridge`, a Folder under `game:GetService("StudioService")`, or create
   it. Plugins open in any order, so both sides do this.
2. Put a `BindableFunction` in it, named with your plugin's id.
3. It receives the input as JSON text and returns JSON text:
   `{"ok":true,"result":...}` or `{"ok":false,"error":"..."}`.

```lua
local HttpService = game:GetService("HttpService")
local StudioService = game:GetService("StudioService")

local folder = StudioService:FindFirstChild("SyncixPluginBridge")
if not folder then
	folder = Instance.new("Folder")
	folder.Name = "SyncixPluginBridge"
	folder.Parent = StudioService
end

local bindable = Instance.new("BindableFunction")
bindable.Name = "my-plugin"
bindable.OnInvoke = function(text)
	local input = HttpService:JSONDecode(text)
	return HttpService:JSONEncode({ ok = true, result = { received = input } })
end
bindable.Parent = folder
```

Syncix opens no undo recording around a call: record your own with
`ChangeHistoryService`. What your plugin changes in the place reaches the disk like any
other edit. An answer has to fit in a Studio request (about 900 KB). A call that timed out
may still finish in Studio; its answer is dropped. While sync is paused, calls time out.

`StudioService` as a home for the folder is not an official Roblox API; it was tested on
Studio 0.745.

## Targets

`target=` takes a full UUID, an 8-character short UUID, a name, or a dot path
(`Workspace.Simulator.SellPad`). A name that matches more than one object is a `409`,
with the candidates in the message.

## Example

```bash
TOKEN=$(cat .syncix/token)
PORT=$(cat .syncix/port)

curl -s "http://127.0.0.1:$PORT/health" | jq '{project, version, port}'

curl -s -H "X-Syncix-Token: $TOKEN" \
     "http://127.0.0.1:$PORT/model/object?target=Workspace.Ground" | jq .

curl -s -X POST -H "X-Syncix-Token: $TOKEN" -H "Content-Type: application/json" \
     -d '{"event_type":"PROPERTY_UPDATE","data":{"target":"Ground","property":"Transparency","value":0.5}}' \
     "http://127.0.0.1:$PORT/commands"
```

## Importing files

`syncix import <path> [parent]` takes any of these. `parent` is a name or an id and
defaults to `Workspace`.

| File | Becomes |
|---|---|
| a folder, or `.json` with a `syncix_id` | the tree written in Syncix's layout |
| `.rbxm`, `.rbxmx`, `.rbxl`, `.rbxlx` | the instances inside; a place's services merge into this place's |
| `.lua`, `.luau` | a ModuleScript; `Name.server.lua` a Script, `Name.client.lua` a LocalScript |
| `.json`, `.toml` | a ModuleScript that returns the data as a table |
| `.csv` | a LocalizationTable |
| any other text | a StringValue |
| `.png`, `.jpg`, `.bmp`, `.tga` | uploaded, then a Decal (an ImageLabel when the parent is a GUI) |
| `.mp3`, `.ogg`, `.wav`, `.flac` | uploaded, then a Sound |
| `.mp4`, `.webm`, `.mov` | uploaded, then a VideoFrame |
| `.fbx`, `.glb`, `.gltf`, `.obj` | cut under 20,000 triangles a piece if needed, uploaded, then a Model |

Media goes through the Open Cloud Assets API. Without `--confirm` the command only says
what it would upload. It needs:

- `SYNCIX_API_KEY`: an Open Cloud key with the `asset:read` and `asset:write` scopes.
- An owner: `--user <id>` or `--group <id>`, or in `syncix.toml`:

  ```toml
  [assets]
  user_id = 123456     # or group_id = 7890
  ```

Roblox moderates images, sounds and videos; until it has, only their owner sees them.

The Syncix plugin puts an uploaded image or model in place itself, through the plugin
bridge under the id `syncix.insert_asset`. That id is reserved and is not listed.

### Cutting a model

`syncix mesh split <model> [-o file] [--limit n]` writes `<model>_split.<ext>` next to
the model. Faces are sorted along the longest side of the mesh and cut where the
triangle count reaches its share, so a 100,000 triangle mesh under a 20,000 limit becomes
five pieces. UVs, materials, skin weights and morph targets go with every piece; a mesh
without normals gets them from the whole mesh first, so there is no seam where pieces
meet. `.glb`, `.gltf` and `.obj` are cut by Syncix; `.fbx`, and a glTF stored with
Draco, meshopt or quantization, are cut in Blender, which must then be installed.

## Environment variables

| Variable | Used by | What it does |
|---|---|---|
| `SYNCIX_PORT` | every CLI command that talks to a core | The port of the core to use. Without it the CLI takes the project folder's core, or the first one it finds. A program driving the CLI for one project sets it so the command can never reach another project. |
| `SYNCIX_API_KEY` | `syncix upload`, `syncix import` of media | Roblox Open Cloud key. Read from the environment only — a key in `syncix.toml` is refused, because that file goes into version control. |
| `SYNCIX_BLENDER` | `syncix mesh split`, `syncix import` of a model | Path to Blender, when it is not on `PATH` or in its usual install folder. |
| `SYNCIX_OPEN_CLOUD_URL` | `syncix import` of media | Base URL of the Open Cloud API, for a proxy. Default `https://apis.roblox.com`. |
| `RUST_LOG` | the core | log filter, e.g. `RUST_LOG=debug` or `RUST_LOG=syncix_core=trace`. Default `info,syncix_core=debug`. |

Nothing else is read from the environment. Every other setting lives in
`syncix.toml`; `syncix config` prints what is actually in effect and
`syncix config --schema` prints the JSON schema for your editor.

## Files the core writes

| Path | What it is |
|---|---|
| `.syncix/port` | the port actually bound, so nobody has to guess 8080. Removed on exit. |
| `.syncix/token` | the token above. |
| `.syncix/place` | which Roblox place this folder is bound to. |
| `.syncix/syncix-core.log` | the core's log. |
| `.syncix/trash/<run>/` | files the reconciler removed or replaced, newest runs kept. |
| `sourcemap.json` | for luau-lsp, when `editor.sourcemap` is on. |
