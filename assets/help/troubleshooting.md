# Troubleshooting

## The program stopped

Documents with unsaved changes are copied to a recovery folder every few minutes (Preferences sets the interval). At the next start a window offers to recover or delete them.

## The program does not start

- **FUSE 2 missing** ("error loading libfuse.so.2", "AppImages require FUSE to run"): install FUSE 2 (Debian/Ubuntu 22.04: `libfuse2`; Ubuntu 24.04 and Debian 13: `libfuse2t64`; Fedora: `fuse-libs`; Arch: `fuse2`), or start the AppImage without mounting it: `APPIMAGE_EXTRACT_AND_RUN=1 ./NorseVecpixel-*.AppImage`, or `./NorseVecpixel-*.AppImage --appimage-extract-and-run`. The starter made by `tools/integration/install.sh` does this by itself when FUSE 2, `/dev/fuse` or `fusermount` is missing (containers, sandboxes).
- **No Vulkan driver**: the program explains it on the terminal (and as a notification when it was started from a menu). Install the Vulkan driver for your GPU (`mesa-vulkan-drivers` on Debian, Ubuntu and Fedora; `vulkan-radeon`, `vulkan-intel` or `nvidia-utils` on Arch). Mesa's software Vulkan (lavapipe) works without a GPU, slower: `VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json`.
- **Too old system**: the AppImage needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12 or newer) and fontconfig.
- **No window at all**: try the other display backend, `NORSEVECPIXEL_BACKEND=x11` or `NORSEVECPIXEL_BACKEND=wayland`.

## Graphics

Run `norsevecpixel --gpu-info` to see which graphics devices were found. A message that a canvas or picture is too big for the graphics card means it exceeds the texture limit; see [performance](topic:performance). The status bar shows the active GPU name; "llvmpipe" means software rendering.

If the graphics driver resets or the GPU stops responding while the program runs, the window cannot draw any more: the program writes a recovery copy of every document with unsaved changes, says so in a notification (with "Start again", where the desktop offers it), and closes. Start it again and the recovery window offers the documents. When the graphics card only runs out of memory, the copies are written too and a message asks you to save; the program keeps running.

## Pictures do not paste

Copying and pasting pictures (not text) uses the desktop's clipboard tools: install `wl-clipboard` on Wayland or `xclip` on X11. See [files and formats](topic:files-and-formats).

## AI keys are forgotten

Keys are kept in the desktop's keyring (Secret Service: GNOME Keyring, KWallet). Without a running keyring they last only for the session; the AI settings say which store is in use.

## The program is missing from the menu or from "Open with"

Run `tools/integration/install.sh --releases <folder with the AppImage>` from a source checkout (see the README). It writes the desktop file and icons for your user only; `uninstall.sh` takes them away again.

## A pen does not draw

Help > Input Monitor lists what the mouse, pen and touch send. Pen pressure needs a Wayland session with tablet support.

## Pen strokes are less even in one direction

Many desktops map a tablet over all screens together. With more than one screen the tablet is then stretched differently across and down, so strokes in one direction are noisier. Map the tablet to the one screen you draw on:

- **KDE Plasma:** System Settings > Drawing Tablet > Output.
- **GNOME:** Settings > Wacom Tablet > Map to Monitor.
- **Hyprland:** set the tablet's output to the name of your screen (`hyprctl monitors` lists them). In a Lua configuration (`hyprland.lua`): `hl.config({ input = { tablet = { output = "DP-1" } } })`; with a modular configuration, put it in any file your `hyprland.lua` loads (for example your general or input module). In the classic `hyprland.conf`: `input { tablet { output = DP-1 } }`. More: the page "Tablets" of the Hyprland wiki.
- **Other desktops:** look for a tablet or pen page in the settings.

When the program notices a pen and several screens it says so in Help > Input Monitor and, once, in the pen settings of the Brush, Eraser and Pencil ("Do not show again" hides it there). It never changes the setting itself.

## Files do not drop onto the window

Dropping needs the native Wayland or X11 session of the program; try `NORSEVECPIXEL_BACKEND=x11` or `wayland` to force one.

## Fonts look wrong or are missing

Document > Font Manager shows missing fonts and can replace them. Extra font folders are set in Preferences.

## Menu and panel text looks too heavy, too light or blurred

Preferences > Interface > Text rendering chooses how the letters of the interface are drawn: Sharp (the default: the font's own hinting with stems fitted to whole pixels, and a blend corrected for the text colour), Balanced (stems where the font puts them: letter shapes a little truer, edges a little softer), Crisp (as Balanced, a little lighter), Soft (unhinted, heavier at small sizes), Classic Linux (as most Linux programs draw text), or Toolkit default (the interface toolkit's own glyphs, without the corrected blend). Documents are not affected.

## Reporting a problem or asking for a feature

Help > Report a Problem… and Help > Request a Feature… open a window with a text that holds the version, build date, operating system, desktop and window system, graphics card and driver, interface scale, and whether the program runs as an AppImage. It never holds file names, folders, your user name, the computer's name or your documents. Read the text, write what happened (or what you want to do) into it, remove anything you do not want to share, and press Copy report. Open GitHub page asks your browser to open the issue page; nothing is filled in or sent by the program. If the browser does not open, copy the address shown in the window.

## Reset things

- Window > Workspaces > Reset to Default restores the panel layout (see [workspaces](topic:workspaces)).
- Edit > Keyboard Shortcuts > Reset all restores the keys.
- Deleting `~/.config/norsevecpixel/settings.txt` resets preferences.

If an agent interface misbehaves, switch it off in Preferences > Agents.
