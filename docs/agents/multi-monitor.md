# Multi-Monitor Coordinates

[Specification index](specification.md)

## Virtual Desktop vs Target-Relative Coordinates

Windows virtual-desktop coordinates can be negative when a secondary monitor sits
left of or above the primary monitor. To keep agent workflows simple and prevent
off-by-monitor mistakes:

- `--monitor <id>` (and the default when omitted, monitor `1`) accepts coordinates
  relative to that monitor's top-left corner `(0, 0)`, in pixels of its default
  screenshot. It validates them against that image size, converts them to physical
  pixels, and adds `(monitor.bounds.x, monitor.bounds.y)`.
- `--app <id>` accepts coordinates relative to the window's top-left corner `(0, 0)`,
  in pixels of its default screenshot, converts them the same way, and adds
  `(window.bounds.x, window.bounds.y)`.
- `--map` replaces the default conversion with that of a cropped or resized screenshot.
- `--abs` accepts raw physical virtual-desktop coordinates directly (including negative values).

## Exact Virtual-Desktop Mouse Dispatch

On Windows, [src/system_mouse.rs](../../src/system_mouse.rs) sends absolute mouse moves
using `SendInput` with `MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`
and exact integer normalization so every physical pixel across all monitors round-trips
without off-by-one drift. Points in dead gaps between monitors are rejected via
`MonitorFromPoint(..., MONITOR_DEFAULTTONULL)` before moving.
