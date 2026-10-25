# Mouse tools and limitations

[Documentation index](../README.md#documentation) · [Browser tools](browser.md)

Movement uses smooth acceleration and deceleration. Short movements and display
edges can limit curvature; this is not a guarantee of human or undetectable input.

## Tools

| Tool | Arguments | Structured result |
| --- | --- | --- |
| `get_mouse_position` | None | `{ "x": ..., "y": ..., "width": ..., "height": ... }` |
| `move_mouse` | Absolute integer `x`, `y`; optional integer `duration_ms` | Observed final `{ "x": ..., "y": ..., "width": ..., "height": ... }` |
| `click_mouse` | `button`: `left` (default), `right`, or `middle` | `{ "completed": true }` |
| `scroll_mouse` | Integer `amount`: -100 through 100; `axis`: `vertical` (default) or `horizontal` | `{ "completed": true }` |

`completed: true` means the OS input call was accepted, not that the target
application performed an action. A zero scroll amount performs no input.
Positive scroll amounts mean down/right; negative amounts mean up/left, in wheel steps.

Coordinates use the primary display's native coordinate space with `(0, 0)` at its
top-left: `0 <= x < width` and `0 <= y < height`. Windows 10+ uses physical pixels
with per-monitor DPI awareness on the input thread. This was checked on one
2560x1440 primary display at 125% scaling; other scale factors and multi-monitor
layouts were not tested. Enigo 0.6.1 on macOS mixes display dimensions in physical pixels with
cursor positions in points, which can produce incorrect coordinates on scaled/Retina
displays. Those displays are unsupported in v1. On Linux/X11, Enigo reads the first
advertised display mode rather than the active mode. Even on a single monitor,
this can report incorrect bounds. Compare the position tool's width/height with
your active desktop resolution before issuing input; configurations where they
differ are unsupported in v1. Use a single display on Linux: primary-monitor
discovery is also unreliable. Multi-monitor control is unsupported on every platform.
Position queries can report a cursor outside the primary display; all mutating
tools reject that starting position. Move targets must be in bounds.

Explicit durations must be 100–5000 ms, including moves to the current position.
The default is `round(clamp(250 + Euclidean distance in pixels, 250, 1500))` ms.
A valid move to the current position emits no movement. Curved paths stay within
display bounds and schedule updates around 120 Hz; actual timing depends on the OS.
Invalid arguments return errors before input is emitted.

## Control and limitations

Mouse operations run sequentially on a dedicated input thread. One additional
request can wait; further requests receive a busy error and should be retried
after the active operation finishes.

MCP request cancellation stops remaining scheduled input for that request.
Over stdio, disconnecting the client, stopping the server, or pressing Ctrl+C when
launched in a terminal stops remaining scheduled input, including queued work on
shutdown. HTTP lifecycle differs; see [Streamable HTTP](setup.md#streamable-http-local).
Input already sent cannot be undone; cancellation is checked between motion updates
and individual wheel steps. An OS input call already in progress must finish first.
Moving the physical mouse is **not** a pause signal: stop the client/server to regain control.

Windows UIPI and privilege boundaries may prevent input into elevated applications.
This project does not bypass them. There are no kernel drivers, protection/evasion
guarantees, multi-monitor control, dragging, keyboard input, remote or
authenticated HTTP access, or HTTP transports other than loopback Streamable HTTP.
Windows window discovery, activation, and screenshots are available through
the optional [desktop tools](browser.md#desktop-window-tools).

