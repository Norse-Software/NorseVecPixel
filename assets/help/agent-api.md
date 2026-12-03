# Agent and MCP API

The running program can be driven by AI agents through the Model Context Protocol. It is **off by default**.

## Turning it on

Preferences > Agents: enable it, then choose which groups of commands agents may use (reading is always on while agents are enabled; edit, view, files, ai and settings are separate switches) and which folders they may read from or write to. The status bar shows how many agents are connected; "Stop all agents" disconnects them.

## Connecting

An agent starts `norsevecpixel --mcp-stdio`. That bridge finds the running program through a socket in the user's runtime folder and a token file only you can read. Nothing is reachable from the network.

## What agents can do

Every command has a name, a description and a schema (see `docs/API.md`). They cover layers, selections, shapes, text, filters, adjustments, files, export, the interface (workspaces, help, shortcuts) and more. Changes appear as undo steps named "Agent: ...". A transaction groups several commands into one step. AI commands only prepare a request: you press Send in the confirmation window.

## Safety

Paths must lie inside the allowed folders, links are resolved first, and overwriting needs an explicit flag. Agent commands cannot read your keys or change folders and permissions.
