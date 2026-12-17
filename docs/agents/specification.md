# Specification

[Documentation index](../../README.md#documentation)

## Intent

Provide a fast, standalone, token-efficient local CLI (`kmm`) for agents and
users to discover monitors and windows, capture 1:1 native PNG screenshots, and
execute realistic OS input either as single commands or validated JSON batches —
without running a centralized server.

## Implemented Scope

- **Discovery**: `kmm monitors`, `kmm apps [monitor_id]` (alias `windows`), `kmm cursor`, `kmm actions`.
- **Window & Capture (Windows)**: `kmm focus <app_id>`, `kmm screenshot <app_id> -o <path>`, `kmm screenshot --monitor <id> -o <path>` (native 1:1 default, optional `--crop` and `--max-size`).
- **Actions**: `move`, `click`, `double-click`, `move-click`, `hold`, `drag`, `scroll-up`, `scroll-down`, `type`, `key`, `wait`.
- **Execution modes**: `--mode human` (default: curved mouse paths and natural variable-cadence typing with 5% QWERTY-neighbor typo + Backspace correction) and `--mode instant` (direct mouse jumps and typing without typos or jitter, while still honoring explicit delays such as `type --delay` and inter-action delays in `run`), overridable per file, block, or action in JSON.
- **Batch execution**: `kmm run <file.json | ->` (alias `execute`) with upfront schema validation, configurable inter-action delays, and fail-fast reporting.
- **Output modes**: compact `|`-delimited / short `OK` output by default, `--verbose` for debugging, `--json` for structured consumption.

## Deliverables

| Deliverable | Status | Document |
| --- | --- | --- |
| Windows desktop discovery, focus, capture | Implemented | [windows-desktop.md](windows-desktop.md) |
| Multi-monitor virtual desktop & relative coords | Implemented | [multi-monitor.md](multi-monitor.md) |

## Accepted Constraints

- Keep KMM strictly local and stateless: no MCP server, no HTTP listener, no background daemon.
- Window IDs are stable lowercase hex `HWND` handles rather than volatile list indices.
- Coordinate targets default to monitor `1`; `--monitor <id>` and `--app <id>` translate relative coordinates to virtual desktop coordinates; `--abs` accepts raw virtual desktop coordinates.
- Scroll uses wheel steps (`1..=100`); pixel-based scroll is deferred until demanded.
- Preserve Windows privilege boundaries, `Ctrl+C` and `Ctrl+Alt+F9` cancellation, defensive button/modifier release, and no automatic retry of uncertain actions.
