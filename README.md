<h1 align="center">Kernel Mouse Move (kmm)</h1>

A standalone Rust CLI for local desktop automation. It discovers monitors and
windows, focuses windows, minimizes/maximizes/resizes/snaps them, captures
native 1:1 PNG screenshots, moves the cursor along smooth curved paths, clicks,
holds, drags, scrolls, types text, sends key combos, and runs multi-step JSON
automations — with zero server setup and
compact, token-efficient output by default.

Smooth movement is not a guarantee of human origin or undetectable input.

## Quick Start

### Requirements

- Rust stable and the platform prerequisites in [Setup](docs/setup.md).
- Windows 10 version 1903+ with the MSVC toolchain and Microsoft C++ Build Tools
  for the primary supported target (monitors, apps, focus, WGC screenshots, and
  multi-monitor virtual-desktop input). macOS and Linux/X11 remain experimental
  for basic mouse/keyboard actions; Wayland is excluded.

### Installation

Build or install from source from the repository root:

```sh
cargo build --release --locked
```

Or install `kmm` directly into your Cargo `PATH`:

```sh
cargo install --path . --locked
```

### Uninstallation

Remove the installed binary (`cargo uninstall kernel-mouse-move`) or delete the
built `target/release/kmm` executable. There is no background service or startup
task. Optionally run `kmm clean` and `kmm config reset` (or remove the optional
config file at `%LOCALAPPDATA%\kmm\config.json` / `~/.config/kmm/config.json`) to
remove cached managed screenshots and saved retention settings.

## Usage

Outputs are compact by default to save tokens. Pass `--verbose` (`-v`) for
detailed debugging output or `--json` for structured JSON.

### Discover monitors and windows

```sh
kmm monitors
# Id|Name|Resolution|Refresh Rate
# 1|Monitor 1|2560x1440|165Hz
# 2|Monitor 2|1080x1920|60Hz

kmm apps 1
# Id|Name|Position|Size|State
# 1a04f2|Google Chrome|0,0|2560x1440|maximized
# 3c08a1|Visual Studio Code|100,100|800x600|normal
```

Window IDs are stable lowercase hex handles (`HWND`), avoiding accidental clicks
on the wrong window if windows open or reorder between commands.

### Manage window state

```sh
kmm window 1a04f2 maximize        # also: minimize, restore
kmm window 1a04f2 resize 800x600  # visible frame, physical pixels
kmm window 1a04f2 snap left       # left right top-left top-right bottom-left bottom-right
kmm window 1a04f2 unsnap          # back to the pre-snap size
# OK window 1a04f2 left
```

`kmm apps` shows each window's `State` (`normal`, `minimized`, `maximized`, or a
docked slot). Snapping uses the real Windows `Win`+arrow shortcuts with
per-step verification.

### Focus and capture screenshots (1:1 native resolution)

```sh
kmm focus 1a04f2
# OK focused 1a04f2

kmm screenshot 1a04f2                    # saves to managed temp dir + auto-prunes old files
# OK C:\Users\...\Temp\kmm\screenshots\kmm-1797545435123-app-1a04f2-4820-0.png 1280x720

kmm screenshot 1a04f2 -o window.png      # explicit path (user-owned, never auto-pruned)
# OK window.png 1280x720

kmm screenshot --monitor 1 -o screen.png
# OK screen.png 2560x1440

kmm config                               # view retention defaults (1d, 50 files, 200MiB)
kmm config set --max-age 2h --max-files 20 --max-size 100MiB
kmm clean                                # remove all managed screenshots (supports --dry-run, --policy, --older-than, --keep, --max-size)
```

Screenshots save at 1:1 native pixel resolution by default so image pixel
coordinates map directly to `--app <id>` or `--monitor <id>` coordinates. Use
`--crop x,y,w,h` or `--max-size <px>` when needed. Omit `-o` to let `kmm` store
ephemeral screenshots in its managed temp directory and automatically prune old
captures without a background daemon.

### Run single actions

Coordinates default to `--monitor 1` (relative to monitor 1's top-left corner).
Use `--monitor <id>` for another monitor, `--app <id>` for window-relative
coordinates, or `--abs` for raw virtual-desktop coordinates (which may be
negative).

```sh
kmm actions
kmm move-click 123,456 --monitor 1
kmm click 200,150 --app 1a04f2 --right
kmm type "Hello, World!"                 # human mode (default): natural cadence + 5% adjacent-key typos
kmm type "Hello, World!" --mode instant  # instant mode: immediate input, no typos
kmm key ctrl+a
kmm scroll-down 3
kmm hold 500 --right
kmm drag 100,100 400,300 --app 1a04f2
```

Use `--mode human` (default) for smooth curved mouse trajectories and human-like
typing (variable cadence plus a 5% chance per character of typing an adjacent
QWERTY key, pausing briefly, backspacing, and retyping the right character), or
`--mode instant` to jump directly and type without typos, while still honoring
explicit delays (`type --delay`, `move-click --delay`, `wait`, `hold`, and
inter-action `delay_ms` in `kmm run`). `--mode` is accepted by movement, click,
drag, `type`, and `run` commands.

### Run batch JSON automations

```sh
kmm run automation.json --monitor 1
# or pipe directly via stdin:
cat automation.json | kmm run -
```

```json
{
  "delay_ms": 120,
  "mode": "human",
  "automations": [
    {
      "app": "1a04f2",
      "actions": [
        { "type": "focus", "value": "1a04f2" },
        { "type": "move-click", "value": [123, 456] },
        { "type": "type", "value": "Hello, World!" },
        { "type": "key", "value": "enter" }
      ]
    },
    {
      "monitor": 2,
      "actions": [
        { "type": "move-click", "value": [789, 101] },
        { "type": "scroll-down", "value": 3 }
      ]
    }
  ]
}
```

All JSON is validated upfront before any OS input is dispatched. Execution is
fail-fast (no automatic retry of uncertain actions), and pressing `Ctrl+C` or
`Ctrl+Alt+F9` (Windows) cancels immediately and releases any held buttons or
modifiers (exit code `130`).

See [CLI usage and JSON schema](docs/usage.md) for the complete reference.

## Documentation

- [CLI usage, coordinates, actions, and JSON schema](docs/usage.md)
- [Setup and build prerequisites](docs/setup.md)
- [Architecture](docs/architecture.md)
- [Development and validation](docs/development.md)
- [Contributing and review workflow](docs/contributing.md)
- [Specification index](docs/agents/specification.md), with
  [Windows desktop](docs/agents/windows-desktop.md) and
  [multi-monitor](docs/agents/multi-monitor.md) notes

## Project policies

Run desktop trials only against disposable windows. Preserve privilege
boundaries, cancellation (`Ctrl+C` and `Ctrl+Alt+F9`), defensive release, and
no-retry reporting on uncertain actions. Follow [Contributing](docs/contributing.md).

## LICENSE

Licensing is undecided; this repository does not currently include a license file.
