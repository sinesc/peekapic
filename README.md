# peek-a-pic

A minimal, fast image viewer for Linux, written in Rust with `wgpu`.

## Features

- Windowed and fullscreen modes
- Fit-to-view scaling, cursor-centered wheel zoom and drag panning
- Previous/next navigation with arrow keys or mouse back/forward buttons
- Respects Nemo folder sort order (name, size, type, modification date)
- Lightweight background folder scanning, including large or network folders
- Skips unreadable or corrupt images during navigation
- Views `.cbz` comic archives (ZIP files containing images)
- Preloads neighboring images for fast switching
- Remembers window size, mode and wrap setting in `settings.ini`

## Installation

Run the installer from the repository root:

```sh
./install.sh
```

It installs the Rust toolchain with `rustup` if needed, builds a release binary
and copies it to `~/.local/bin/peekapic`. Make sure `~/.local/bin` is in your
`PATH`.

## Usage

```sh
peekapic path/to/image.png
```

You can also open `.cbz` archives; only images inside the archive are browsed:

```sh
peekapic path/to/comic.cbz
```

You can also set `peekapic` as the default image viewer in your file manager.

### Controls

| Action | Control |
| --- | --- |
| Exit | `Esc` or right click |
| Toggle fullscreen | `F11` or left double-click |
| Next / previous image | `Right` / `Left` or Back / Forward mouse buttons |
| Zoom at cursor | Mouse wheel |
| Zoom to fit | `0` |
| Zoom to 100%, 1/2, 1/4, 1/8, 1/16 and center | `1` ... `5` |
| Pan | Drag with any mouse button |

### Settings

Settings are stored in `$XDG_CONFIG_HOME/peekapic/settings.ini` (or
`~/.config/peekapic/settings.ini`) and saved on exit:

```ini
[view]
mode = windowed
width = 1280
height = 720
wrap = false
max_zoom_100 = false
min_zoom_100 = false
exit_on_right_click = true
```

Set `wrap = true` to wrap around at the first or last image.

Set `max_zoom_100 = true` to cap the initial zoom when opening or navigating to
an image at 100% (original size). Set `min_zoom_100 = true` to ensure the
initial zoom is at least 100%. Both limits only affect the initial fit; you can
still zoom in and out manually afterwards.

Set `exit_on_right_click = false` to disable exiting on right click; right-click
dragging then pans like the other mouse buttons.
