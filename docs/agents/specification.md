# Specification

[Documentation index](../../README.md#documentation)

## Intent

Provide a fast, standalone, token-efficient local CLI (`kmm`) for agents and
users to discover monitors and windows, capture token-efficient PNG screenshots, and
execute OS input either as single commands or validated JSON batches —
without running a centralized server. Administrator windows are reached through
an opt-in session that the user approves once.

## Scope

- **Discovery**: `kmm monitors`, `kmm apps [monitor_id] [--find <text>]` (alias `windows`; `--find` lists the windows whose full title contains the text, ignoring case, and acts on none), `kmm cursor`.
- **Window state (Windows)**: `kmm window <app_id> minimize|maximize|restore|resize <WxH>|snap <slot>|unsnap|close` and the JSON `window` action; `kmm apps` reports `State` (`normal`, `minimized`, `maximized`, or a docked slot).
- **Window & Capture (Windows)**: `kmm focus <app_id>`, `kmm screenshot <app_id> [-o <path>]`, `kmm screenshot --monitor <id> [-o <path>]` (reduced by default to a long edge of at most 1280 px and 1568 visual tokens; optional `--crop`, `--max-size`, `--full` for 1:1 native, and `--no-cleanup`; omitting `-o` stores in KMM's managed temp directory with opportunistic auto-prune).
- **Window as text (Windows)**: `kmm ui <app_id> [--find <text>] [--all]` and the JSON `ui` action list controls as `Role|Name|At` through UI Automation, with `At` in click coordinates (at most 100 rows, names cut at 60 characters).
- **Terminal output (Windows)**: `kmm text <app_id> [--lines N]` and the JSON `text` action print the last lines (default 50, at most 1000 per pane) of a Windows Terminal or classic console window.
- **Elevated session (Windows)**: `kmm session start|stop` and `--session <id>` / `KMM_SESSION` run any command with administrator rights after one UAC approval.
- **Screenshot Cleanup & Config (cross-platform)**: `kmm clean` (`--all`, `--policy`, `--older-than`, `--keep`, `--max-size`, `--dry-run`) and `kmm config` (`show`, `set`, `reset` for age/count/size limits and managed directory, plus env overrides).
- **Actions**: `move`, `click`, `double-click`, `move-click`, `hold`, `drag`, `scroll-up`, `scroll-down`, `type`, `key`, `wait`.
- **Execution modes**: `--mode instant` (default: direct mouse jumps and typing without typos or jitter, while still honoring explicit delays such as `type --delay` and inter-action delays in `run`) and `--mode human` (opt-in: curved mouse paths and natural variable-cadence typing with 5% QWERTY-neighbor typo + Backspace correction), overridable per file, block, or action in JSON.
- **Batch execution**: `kmm run <file.json | ->` (alias `execute`) with upfront schema validation, configurable inter-action delays, screenshot lines, `ui` listings, and lost-foreground warnings in the compact output, and fail-fast reporting that keeps the output of completed steps.
- **Output modes**: compact `|`-delimited / short `OK` output by default, `--verbose` for debugging, `--json` for structured consumption.
- **Agent skill**: [skills/kmm/SKILL.md](../../skills/kmm/SKILL.md), the minimum an agent needs to use `kmm`.

## Design Notes

- [Windows desktop discovery, focus, and capture](windows-desktop.md)
- [Multi-monitor virtual desktop and relative coordinates](multi-monitor.md)

## Accepted Constraints

- Keep KMM strictly local: no MCP server, no HTTP listener, no installed or automatically started daemon, and no session state on disk (only an optional local `config.json` for CLI retention settings, and strict `kmm-*.png` scoping for managed screenshot cleanup).
- The only background process is the helper of an elevated session: started on request, approved through UAC, visible as a minimized window, ended by `stop`, closing it, `Ctrl+Alt+F9`, or 30 idle minutes. Elevation is never implicit: without `--session` or `KMM_SESSION` a command runs as the caller.
- Window IDs are stable lowercase hex `HWND` handles rather than volatile list indices.
- Coordinate targets default to monitor `1`; `--monitor <id>` and `--app <id>` translate relative coordinates to virtual desktop coordinates; `--abs` accepts raw virtual desktop coordinates.
- Relative coordinates are pixels of the target's default screenshot. Its size is a pure function of the target size, so no state is kept; non-default captures print the target and `--map` to pass back. Window and monitor geometry (`apps`, `monitors`, `window resize`) stays in physical pixels.
- `text` is read-only and reads terminal windows only, so field values of other applications stay unread.
- `ui` is read-only and reads element names only, never field values; it never invokes, focuses, or sets anything through UI Automation. It fails after 10 s without an answer instead of retrying.
- `window close` is a request, like clicking the X: it is never forced or re-sent, dialogs are never answered, and no process is killed.
- Scroll uses wheel steps (`1..=100`).
- Preserve Windows privilege boundaries, `Ctrl+C` and `Ctrl+Alt+F9` cancellation, defensive button/modifier release, and no automatic retry of uncertain actions. The only bounded retry is the idempotent foreground request before each `snap`/`unsnap` key (5 attempts); input is never re-sent.
