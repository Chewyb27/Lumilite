# Connections (MCP)

Lumilite can use tools that live in other programs through MCP, the Model Context Protocol. Add a program in
**Settings → Connections**. Its tools are offered to the model as `mcp__<id>__<tool>` and every call goes through the
approval system: a tool the program marks read-only runs without asking, everything else asks first. Each tool's
setting can be changed on the same page.

A program that isn't running is left out of that turn and tried again about 20 seconds later, so you can open and
close it while Lumilite is running.

## Unreal Engine 5.9

1. In your `.uproject`, enable the `ModelContextProtocol` and `AllToolsets` plugins (or Edit → Plugins).
2. Start the server: run `ModelContextProtocol.StartServer` in the editor console, or have it start every time by
   adding this to `<Project>/Saved/Config/WindowsEditor/EditorPerProjectUserSettings.ini`:

   ```ini
   [/Script/ModelContextProtocolEngine.ModelContextProtocolSettings]
   bAutoStartServer=True
   ```
3. In Lumilite: Settings → Connections → **+ Unreal Engine**. It shows **Connected** with four tools.

The editor offers four tools. `list_toolsets`, `describe_toolsets` and `describe_tools` look things up and run without
asking. `call_tool` runs any of the editor's tools (spawn actors, edit Blueprints, materials, Sequencer, Live Coding…)
and asks each time. The approval card names the editor tool it is about to run, so "Always allow" applies to that tool
only (for example `LevelTools.spawn_actor`), not to every editor tool.

Save your project before asking for big changes: not every editor change can be undone.

Small local models find the look-up-then-call steps hard. A 27B+ model or a cloud model does much better.

If the editor uses another port (`ServerPortNumber=` in the same ini section), change the address on the
Connections page.

## Other programs

**+ Another MCP server** takes a name and an address. Supported today: the Streamable HTTP transport, with plain
`http://` only for programs on this PC (`127.0.0.1` / `localhost`) and `https://` for anything else. For a server that
isn't on this PC, arguments that contain a stored key or a secret memory are refused before they are sent.

Not supported yet: servers that start as a command (stdio) and servers that need a sign-in (OAuth or a token). Both
fit `src/mcp.rs` without changing the rest: a stdio transport implements the `Transport` trait and is picked in
`connect()`, and a token would come from the credential store (`keystore.rs`), never from settings.
