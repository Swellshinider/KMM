# Mouse tools and limitations

[Documentation index](../README.md#documentation) · [Browser tools](browser.md)

Movement uses smooth acceleration and deceleration. Short movements and display
edges can limit curvature; this is not a guarantee of human or undetectable input.

## Tools

| Tool | Arguments | Structured result |
| --- | --- | --- |
| `get_mouse_position` | None | `{ "x": ..., "y": ..., "width": ..., "height": ..., "desktop": { "x": ..., "y": ..., "width": ..., "height": ... } }` |
| `move_mouse` | Absolute integer `x`, `y`; optional integer `duration_ms` | Observed final position, in the same shape as `get_mouse_position` |
| `click_mouse` | `button`: `left` (default), `right`, or `middle` | `{ "completed": true }` |
| `scroll_mouse` | Integer `amount`: -100 through 100; `axis`: `vertical` (default) or `horizontal` | `{ "completed": true }` |

`completed: true` means the OS input call was accepted, not that the target
application performed an action. A zero scroll amount performs no input.
Positive scroll amounts mean down/right; negative amounts mean up/left, in wheel steps.

On Windows, coordinates are physical pixels in the virtual desktop: `(0, 0)` is
the primary display's top-left, and monitors left of or above it have negative
coordinates. `width`/`height` are the primary display's size, kept for older clients;
`desktop` is the rectangle containing every monitor. `move_mouse` accepts any point
on a monitor, so a target inside `desktop` but in a gap between differently sized
monitors is rejected. Windows moves use `SendInput` with `MOUSEEVENTF_VIRTUALDESK`
(Enigo only reaches the primary display). The input thread is per-monitor DPI aware;
use `list_monitors` (desktop mode) for each monitor's bounds, DPI, and scale.
The final position is read back from the OS after every move, so check it when
monitors use different scales.

Moves were checked on a 125% primary with a 100% portrait secondary on its left;
other layouts (secondaries on other sides, three or more monitors) are untested, as
listed in the [specification](agents/specification.md#4-support-two-or-more-monitors). On macOS
and Linux, `desktop` is the main display at `(0, 0)` and multi-monitor control is
unsupported: Enigo 0.6.1 on macOS mixes display dimensions in physical pixels with
cursor positions in points (wrong on scaled/Retina displays), and on Linux/X11 it
reads the first advertised display mode rather than the active one. Compare the
position tool's width/height with your active desktop resolution before issuing
input; configurations where they differ are unsupported.
A cursor that is not on any monitor is reported by position queries, but every
mutating tool rejects that starting position.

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
guarantees, multi-monitor control on macOS and Linux, dragging, general keyboard input
(only the browser tools type, and only into the bound browser window), remote or
authenticated HTTP access, or HTTP transports other than loopback Streamable HTTP.
Windows window discovery, activation, and screenshots are available through
the optional [desktop tools](browser.md#desktop-window-tools).

