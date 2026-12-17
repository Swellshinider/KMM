# Multi-Monitor Coordinates

[Specification index](specification.md)

## Virtual Desktop vs Target-Relative Coordinates

Windows virtual-desktop coordinates can be negative when a secondary monitor sits
left of or above the primary monitor. To keep agent workflows simple and prevent
off-by-monitor mistakes:

- `--monitor <id>` (and the default when omitted, monitor `1`) accepts coordinates
  relative to that monitor's top-left corner `(0, 0)`, validates `0 <= x < width`
  and `0 <= y < height`, and adds `(monitor.bounds.x, monitor.bounds.y)`.
- `--app <id>` accepts coordinates relative to the window's top-left corner `(0, 0)`,
  validates `0 <= x < window.width` and `0 <= y < window.height`, and adds
  `(window.bounds.x, window.bounds.y)`.
- `--abs` accepts raw physical virtual-desktop coordinates directly (including negative values).

## Exact Virtual-Desktop Mouse Dispatch

On Windows, [src/system_mouse.rs](../../src/system_mouse.rs) sends absolute mouse moves
using `SendInput` with `MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`
and exact integer normalization so every physical pixel across all monitors round-trips
without off-by-one drift. Points in dead gaps between monitors are rejected via
`MonitorFromPoint(..., MONITOR_DEFAULTTONULL)` before moving.
