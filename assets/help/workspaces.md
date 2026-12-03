# Workspaces

A workspace remembers how the program is arranged: the panels and where they sit, the side of the tool column and the panels, and the tools shown for each persona.

## Using them

Window > Workspaces:

- **Save Current Layout** asks for a name and stores it.
- Click a saved name to switch to it.
- Each saved workspace can be renamed or deleted.
- **Reset to Default** returns to the standard arrangement.

Workspaces are small text files in `~/.config/norsevecpixel/workspaces/`, named after a cleaned version of the name. They can be copied between computers.

Agents can use `workspace_list`, `workspace_save`, `workspace_load` and `workspace_delete`. See [agent API](topic:agent-api) and [getting started](topic:getting-started).
