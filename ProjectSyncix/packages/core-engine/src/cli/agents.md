# Working on this Roblox place

This folder is kept in sync with a Roblox Studio place by [Syncix](https://github.com/Syqopat/Syncix).
What is in Studio is in `src/`, and a change on either side reaches the other by itself.

## Files

- `src/<Service>/...` mirrors Studio's Explorer. A folder is an instance with children.
- Scripts are plain files: `Name.server.lua` is a Script, `Name.client.lua` a LocalScript,
  `Name.lua` a ModuleScript. Edit them here; Studio gets the change.
- Other instances are `Name.<class>.json` files holding their properties.
  Prefer the commands below to editing these by hand.
- Never edit or delete `.syncix/`. Deleted files go to `.syncix/trash`; `syncix restore`
  brings them back.

## Commands

Every command takes `--json` where it reads something.

| Task | Command |
| --- | --- |
| Is Studio connected? | `syncix status` |
| Look around | `syncix tree Workspace`, `syncix find Door`, `syncix props Workspace.Door` |
| Types of a class | `syncix describe Part`, `syncix describe TextLabel Size` |
| What the user selected | `syncix selection` |
| Create, change, remove | `syncix new Part Box Workspace`, `syncix set Workspace.Box Size 4,1,2`, `syncix rename`, `syncix mv`, `syncix rm <target> --yes` |
| Many edits at once | `syncix apply plan.json` (`--dry-run` first) |
| Ask Studio anything | `syncix run "return #workspace:GetDescendants()"` |
| Test the game | `syncix play --for 10` prints what the game printed, errors included |
| Read the Output window | `syncix output --errors` |
| Follow the user's edits | `syncix watch --json` |
| Bring in a file | `syncix import model.rbxm Workspace` |

Values are typed as text: `4,1,2` (Vector3), `1,0,1,0` (UDim2), `Really red` or `#ff0000`
(colours), `Neon` (enums), a path for a reference.

## MCP

`syncix mcp` serves the same tools over MCP. For Claude Code:

```bash
claude mcp add syncix -- syncix mcp
```

## Rules

- Check `syncix status` before changing anything; with Studio closed nothing is applied.
- Do not run `syncix upload --confirm` or `syncix import ... --confirm`: they publish to
  Roblox and only the user decides that.
- After a change, read it back (`syncix props`) or test it (`syncix play`).
