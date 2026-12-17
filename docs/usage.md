# CLI Usage and JSON Schema

[Documentation index](../README.md#documentation)

## Global Flags

- `-v, --verbose` — Detailed output (resolved virtual coordinates, DPI, timing, per-step logs in `run`).
- `--json` — Compact single-line JSON output (conflicts with `--verbose`).
- `--mode <human|instant>` — Execution mode (default: `human`).
  - `human`: smooth curved mouse paths and natural variable-cadence typing (~75 ms/char by default) with a 5% per-character chance of mistyping a physically adjacent QWERTY key, pausing briefly, sending `Backspace`, and retyping the correct character.
  - `instant`: direct mouse jumps and immediate character typing with no typos, while still preserving inter-action `delay_ms` in `kmm run`, explicit `wait`, and explicit `hold` durations.
- `-h, --help` — Show help for `kmm` or any subcommand.
- `-V, --version` — Show version.

## Exit Codes

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Runtime, OS, target, or JSON validation error (`ERR: ...` on `stderr`) |
| `2` | Invalid CLI arguments |
| `130` | Cancelled by `Ctrl+C` or `Ctrl+Alt+F9` |

## Coordinate Targets

All coordinate actions accept at most one target flag:

- *(default)* — Monitor `1` (the primary monitor), origin `(0, 0)` at its top-left corner.
- `--monitor <id>` — Relative to monitor `<id>`'s top-left corner `(0, 0)`. Out-of-bounds coordinates are rejected without moving the cursor.
- `--app <id>` — Relative to window `<id>`'s top-left corner `(0, 0)`. Matches 1:1 window screenshots. Minimized windows are refused until focused.
- `--abs` — Raw physical virtual-desktop coordinates (may be negative on monitors left of or above the primary).

## Subcommands

### Discovery

```sh
kmm monitors
kmm apps [monitor_id]     # alias: windows
kmm cursor [--monitor <id> | --app <id> | --abs]
kmm actions
```

- `kmm monitors` sorts monitors deterministically (primary = `1`, then by `(x, y)`) and prints `Id|Name|Resolution|Refresh Rate`.
- `kmm apps <monitor_id>` prints `Id|Name|Position|Size` with `Position` relative to that monitor (minimized windows show `minimized` instead of raw off-screen coordinates). Omitting `<monitor_id>` lists all monitors with a `Monitor` column.
- `Id` is the window's lowercase hex `HWND` (e.g. `1a04f2`). Commands also accept `0x1A04F2`.

### Window Focus and Screenshots

```sh
kmm focus <app_id>
kmm screenshot <app_id> -o <path.png> [--crop x,y,w,h] [--max-size <px>]
kmm screenshot --monitor <id> -o <path.png> [--crop x,y,w,h] [--max-size <px>]
```

- `focus` restores minimized windows and verifies foreground activation within 2 seconds; Windows privilege or foreground-lock denials are reported as errors.
- `screenshot` captures via Windows Graphics Capture (including covered windows without changing focus) and writes PNG at 1:1 native resolution by default.

### Mouse, Keyboard, and Timing Actions

```sh
kmm move <x,y> [--monitor <id> | --app <id> | --abs] [--duration <ms>]
kmm click [x,y] [--monitor <id> | --app <id> | --abs] [--right | --middle]
kmm double-click [x,y] [--monitor <id> | --app <id> | --abs] [--right | --middle]
kmm move-click <x,y> [--monitor <id> | --app <id> | --abs] [--right | --middle] [--duration <ms>] [--delay <ms>]
kmm hold <ms> [x,y] [--monitor <id> | --app <id> | --abs] [--right | --middle]
kmm drag <x1,y1> <x2,y2> [--monitor <id> | --app <id> | --abs] [--right | --middle] [--duration <ms>]
kmm scroll-up <steps>
kmm scroll-down <steps>
kmm type <text> [--delay <ms>]
kmm key <combo>
kmm wait <ms>
```

Limits and notes:
- `--duration`: `100..=5000` ms (default adapts to distance, `250..=1500` ms).
- `hold`: `1..=30000` ms; button is always released on error or cancellation.
- `scroll-up` / `scroll-down`: `1..=100` wheel steps (notches).
- `type`: `1..=10000` characters, no control characters (`\n`, `\t`, etc.); use `key enter` or `key tab` for control keys. In `human` mode (default), `--delay <ms>` sets the base per-character cadence (defaults to ~75 ms with jitter) and each character with a QWERTY neighbor has a 5% chance of entering a nearby wrong key, pausing briefly, pressing `Backspace`, and retyping the correct character. In `instant` mode, characters are sent immediately with no delay and no typos.
- `key`: supports modifiers (`ctrl`, `alt`, `shift`, `win`/`meta`) + named keys (`enter`, `tab`, `esc`, `space`, `backspace`, `delete`, `home`, `end`, `pageup`, `pagedown`, `up`, `down`, `left`, `right`, `capslock`, `f1`–`f12`) or single ASCII letters/digits (`a`–`z`, `0`–`9`), e.g. `ctrl+shift+t`.

## Batch JSON Execution (`kmm run`)

```sh
kmm run automation.json [--monitor <id> | --app <id> | --abs] [--delay <ms>] [--mode <human|instant>]
kmm run - [--delay <ms>] [--mode <human|instant>]   # read JSON from stdin (alias: execute)
```

```json
{
  "delay_ms": 120,
  "mode": "human",
  "automations": [
    {
      "monitor": 1,
      "delay_ms": 80,
      "mode": "instant",
      "actions": [
        { "type": "focus", "value": "1a04f2" },
        { "type": "move-click", "value": [123, 456], "button": "left", "delay_ms": 50, "mode": "human" },
        { "type": "type", "value": "Hello, World!", "delay_ms": 50 },
        { "type": "key", "value": "enter" },
        { "type": "wait", "value": 300 },
        { "type": "scroll-down", "value": 3 },
        { "type": "hold", "value": 500, "button": "right" },
        { "type": "drag", "from": [100, 100], "to": [400, 300] },
        { "type": "screenshot", "output": "after.png" }
      ]
    }
  ]
}
```

Delay precedence between actions: `block.delay_ms` > `file.delay_ms` > CLI `--delay` > default (`50` ms). Inter-action `delay_ms` is preserved in both `human` and `instant` modes.
Mode precedence per action: `action.mode` > `block.mode` > `file.mode` > CLI `--mode` > default (`human`).
Target precedence per action: `action` (`monitor`/`app`/`abs`) > `block` > CLI target > default monitor `1`.
Unknown JSON fields are rejected before any action runs.

## Emergency Stop & Cancellation

- Press `Ctrl+C` in the terminal or `Ctrl+Alt+F9` globally on Windows to abort any running movement, hold, drag, typing, or batch run immediately.
- Held mouse buttons and modifier keys are released defensively before exiting with code `130`.
