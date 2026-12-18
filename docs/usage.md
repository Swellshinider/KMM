# CLI Usage and JSON Schema

[Documentation index](../README.md#documentation)

## Global Flags

- `-v, --verbose` — Detailed output (resolved virtual coordinates, DPI, timing, per-step logs in `run`).
- `--json` — Compact single-line JSON output (conflicts with `--verbose`).
- `-h, --help` — Show help for `kmm` or any subcommand.
- `-V, --version` — Show version.

## Execution Modes (`--mode <human|instant>`)

`--mode` is accepted by the commands that move the mouse or type (`move`, `click`, `double-click`,
`move-click`, `hold`, `drag`, `type`, `run`); other commands reject it with exit code `2`. Default: `human`.

- `human`: smooth curved mouse paths and natural variable-cadence typing (~75 ms/char by default) with a 5% per-character chance of mistyping a physically adjacent QWERTY key, pausing briefly, sending `Backspace`, and retyping the correct character.
- `instant`: direct mouse jumps (a `drag` pauses 50 ms after pressing and before releasing so apps and window title bars register it) and typing with no typos or jitter. Explicit delays are still honored: `--delay`/`delay_ms` on `type` is a fixed per-character delay (default `0`), plus inter-action `delay_ms` in `kmm run`, `move-click` `--delay`, `wait`, and `hold` durations.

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
- `kmm apps <monitor_id>` prints `Id|Name|Position|Size|State` with `Position` relative to that monitor (minimized windows show `minimized` instead of raw off-screen coordinates). Omitting `<monitor_id>` lists all monitors with a `Monitor` column.
- `State` is `normal`, `minimized`, `maximized`, or a docked slot: `left`, `right`, `top-left`, `top-right`, `bottom-left`, `bottom-right`. Windows has no "is snapped" flag, so docked slots are inferred when the visible frame matches that half/quarter of the monitor work area (within 6 px); a window placed by hand exactly on a slot reads as docked. `--json` exposes the same value as `state`.
- `Id` is the window's lowercase hex `HWND` (e.g. `1a04f2`). Commands also accept `0x1A04F2`.

### Window State

```sh
kmm window <app_id> minimize | maximize | restore
kmm window <app_id> resize <WIDTHxHEIGHT>
kmm window <app_id> snap <left|right|top-left|top-right|bottom-left|bottom-right>
kmm window <app_id> unsnap
```

Each command prints `OK window <id> <state>` with the state read back after the change, and fails if the window does not reach it (2 seconds for the window API, 5 seconds after a `snap`/`unsnap` key).

- `minimize`, `maximize`, and `restore` use the window API. `restore` leaves a normal or docked window unchanged; use `unsnap` for docked windows.
- `resize` sets the **visible frame** in physical pixels (the `Size` shown by `kmm apps` and in window screenshots). It refuses minimized or maximized windows, and fails if the app enforces a different size (minimum or fixed size).
- `snap` and `unsnap` drive the real Windows snap with `Win`+arrow keys: KMM focuses the window before every key, sends one combo, and verifies the resulting state before the next key. Sequences follow a table verified on Windows 11 build 26200 (single monitor). Before each key, a denied foreground request is retried automatically (up to 5 attempts) and the result is awaited up to 5 s; the key itself is never re-sent, and the final state must equal the requested one. `unsnap` (also valid from `maximized`) returns the window to its pre-snap size. A minimized window is restored first. A window you placed by hand exactly on a slot reads as docked, so `unsnap` may move it instead of leaving it: the step then fails with a state mismatch.
- Snap Assist takes the foreground after docking; KMM waits for it between steps and tries to hand the foreground back at the end (best effort). If the foreground could not be handed back, the step still succeeds but prints `(not foreground; run focus before further input)`; run `focus` before further input in that case. Keys cannot reach elevated windows; that surfaces as a state mismatch error.

### Window Focus, Screenshots, and Cleanup

```sh
kmm focus <app_id>
kmm screenshot <app_id> [-o <path.png>] [--crop x,y,w,h] [--max-size <px>] [--no-cleanup]
kmm screenshot --monitor <id> [-o <path.png>] [--crop x,y,w,h] [--max-size <px>] [--no-cleanup]
kmm clean [--all | --policy | [--older-than <dur>] [--keep <n>] [--max-size <size>]] [--dry-run]
kmm config [show | set [--max-age <dur|off>] [--max-files <n|off>] [--max-size <size|off>] [--dir <path|default>] | reset]
```

- `focus` restores minimized windows and verifies foreground activation within 2 seconds; Windows privilege or foreground-lock denials are reported as errors.
- `screenshot` captures via Windows Graphics Capture (including covered windows without changing focus) and writes PNG at 1:1 native resolution by default.
  - When `-o` is **provided**, the file is user-owned and never auto-pruned (`--no-cleanup` conflicts with `-o`; avoid saving `kmm-*.png` directly inside the managed directory if you want `kmm clean` never to match it).
  - When `-o` is **omitted**, KMM saves a uniquely named `kmm-*.png` file inside its managed directory (`%TEMP%\kmm\screenshots` on Windows, `$TMPDIR/kmm/screenshots` on macOS, or `$XDG_RUNTIME_DIR`/`$XDG_CACHE_HOME`/`~/.cache` `kmm/screenshots` on Linux), prints the full path, and opportunistically auto-prunes older `kmm-*.png` files according to the effective retention policy (never removing the file just written, and never following symlinks). Pass `--no-cleanup` to skip auto-prune on a single capture.
- `clean` removes KMM-managed `kmm-*.png` files from the managed directory:
  - `kmm clean` (or `kmm clean --all`) deletes all managed screenshots.
  - `kmm clean --policy` applies the effective configured retention policy without taking a screenshot.
  - `--older-than <dur>` (e.g. `30m`, `24h`, `7d`), `--keep <n>`, and `--max-size <size>` (e.g. `50MB`, `200MiB`, `1GB`) can be combined to prune oldest managed files first.
  - `--dry-run` previews matching files and bytes without deleting anything.
- `config` manages screenshot retention preferences persisted in `%LOCALAPPDATA%\kmm\config.json` (Windows) or `$XDG_CONFIG_HOME/kmm/config.json` / `~/.config/kmm/config.json` (Unix):
  - Defaults: `max_age=1d` (24h), `max_files=50`, `max_size=200MiB`, and a per-user default managed directory. Relative `--dir` paths are resolved to absolute paths when persisted.
  - Pass `off` (or `none`) to disable an individual limit (e.g. `kmm config set --max-age off`); pass `--dir default` to restore the default temp directory.
  - Precedence: environment variables (`KMM_SCREENSHOT_DIR`, `KMM_SCREENSHOT_MAX_AGE`, `KMM_SCREENSHOT_MAX_FILES`, `KMM_SCREENSHOT_MAX_SIZE`, `KMM_CONFIG_PATH`) > saved `config.json` > built-in defaults.

### Mouse, Keyboard, and Timing Actions

```sh
kmm move <x,y> [--monitor <id> | --app <id> | --abs] [--duration <ms>] [--mode <human|instant>]
kmm click [x,y] [--monitor <id> | --app <id> | --abs] [--right | --middle] [--mode <human|instant>]
kmm double-click [x,y] [--monitor <id> | --app <id> | --abs] [--right | --middle] [--mode <human|instant>]
kmm move-click <x,y> [--monitor <id> | --app <id> | --abs] [--right | --middle] [--duration <ms>] [--delay <ms>] [--mode <human|instant>]
kmm hold <ms> [x,y] [--monitor <id> | --app <id> | --abs] [--right | --middle] [--mode <human|instant>]
kmm drag <x1,y1> <x2,y2> [--monitor <id> | --app <id> | --abs] [--right | --middle] [--duration <ms>] [--mode <human|instant>]
kmm scroll-up <steps>
kmm scroll-down <steps>
kmm type <text> [--delay <ms>] [--mode <human|instant>]
kmm key <combo>
kmm wait <ms>
```

Limits and notes:
- `--duration`: `100..=5000` ms (default adapts to distance, `250..=1500` ms).
- `hold`: `1..=30000` ms; button is always released on error or cancellation.
- `scroll-up` / `scroll-down`: `1..=100` wheel steps (notches).
- `type`: `1..=10000` characters, no control characters (`\n`, `\t`, etc.); use `key enter` or `key tab` for control keys. In `human` mode (default), `--delay <ms>` sets the base per-character cadence (defaults to ~75 ms with jitter) and each character with a QWERTY neighbor has a 5% chance of entering a nearby wrong key, pausing briefly, pressing `Backspace`, and retyping the correct character. In `instant` mode, characters are sent with no typos and no jitter; `--delay <ms>` is a fixed per-character delay (default `0`, i.e. immediate).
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
        { "type": "window", "value": "1a04f2", "op": "snap", "slot": "left" },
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

`window` actions take `"value"` (window id) and `"op"` (`minimize`, `maximize`, `restore`, `resize`, `snap`, `unsnap`); `resize` requires `"size": [width, height]`, `snap` requires `"slot"`, and other ops accept neither. Because the example snaps the window it just focused, coordinates after it must be re-read with `kmm apps`.

Omitting `"output"` on a `"screenshot"` action saves to KMM's managed screenshot directory and runs opportunistic auto-prune, reporting the generated path in the step trace.

Delay precedence between actions: `block.delay_ms` > `file.delay_ms` > CLI `--delay` > default (`50` ms). Inter-action `delay_ms` is preserved in both `human` and `instant` modes.
In the example above the block is `instant`, so `type` runs with a fixed 50 ms between characters and no typos; the `move-click` overrides it with `human`.
Mode precedence per action: `action.mode` > `block.mode` > `file.mode` > CLI `--mode` > default (`human`).
Target precedence per action: `action` (`monitor`/`app`/`abs`) > `block` > CLI target > default monitor `1`.
Unknown JSON fields are rejected before any action runs.

## Emergency Stop & Cancellation

- Press `Ctrl+C` in the terminal or `Ctrl+Alt+F9` globally on Windows to abort any running movement, hold, drag, typing, or batch run immediately.
- Held mouse buttons and modifier keys are released defensively before exiting with code `130`.
