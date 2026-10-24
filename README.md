# Kernel Mouse Move

A Rust MCP server for local mouse control over stdio. It reads cursor position,
moves along a gently curved path, clicks, and scrolls using supported OS input APIs.
Claude Code CLI and Codex CLI are supported integration targets from v0.1.
Movement uses smooth acceleration and deceleration; it is not a guarantee of
human-like or undetectable input. Short movements and display edges can limit curvature.

## Build and connect

Install Rust stable and the platform prerequisites:

- **Windows 10+:** the MSVC Rust toolchain and Microsoft C++ Build Tools with the
  MSVC linker and Windows SDK. Windows is the primary target; manual desktop
  testing, including DPI scaling, is pending.
- **macOS (experimental):** Xcode Command Line Tools. Grant Accessibility permission
  to the application launching the server before launch. Automatic permission prompts
  are disabled in this server. Scaled/Retina displays are unsupported in v1;
  even an unscaled single display remains experimental and manually unverified.
- **Linux/X11 (experimental):** an accessible X11 desktop session and native
  libxkbcommon development files. On Ubuntu/Debian install them with
  `sudo apt-get install libxkbcommon-dev`. Enigo 0.6.1 depends on xkbcommon 0.9
  even with its default `x11rb` backend. This backend does not require `libxdo`
  development libraries; those are needed only if selecting the alternative
  `xdo` backend. Wayland is excluded; running under XWayland does not imply
  control of the whole desktop.

From the repository root:

```sh
cargo build --release --locked
```

Both clients launch the same executable over standard MCP stdio, with no arguments,
API keys, or client-specific server flags. Run the client on the computer whose
cursor you want to control, with access to its desktop session.

### Codex CLI

Register the release executable in PowerShell:

```powershell
codex mcp add kernel-mouse-move -- "C:/path/to/KMM/target/release/kernel-mouse-move.exe"
codex mcp get kernel-mouse-move
```

This adds a user-level entry in `~/.codex/config.toml`. Alternatively, add this
table manually to that file, or to `.codex/config.toml` in a trusted project:

```toml
[mcp_servers.kernel-mouse-move]
command = "C:/path/to/KMM/target/release/kernel-mouse-move.exe"
args = []
```

Start a new Codex session and use `/mcp` to check the connection and available tools.
See the [official Codex MCP setup guide](https://developers.openai.com/codex/mcp).

### Claude Code CLI

Register the executable for your user account:

```powershell
claude mcp add --transport stdio --scope user kernel-mouse-move -- "C:/path/to/KMM/target/release/kernel-mouse-move.exe"
claude mcp get kernel-mouse-move
```

Start a new Claude Code session and use `/mcp` to check the connection. To share
the setup with a project instead, use `--scope project`; Claude Code writes a
`.mcp.json` entry and asks users to approve the project server. A JSON configuration
for Claude Code or other clients using `mcpServers` looks like this:

```json
{
  "mcpServers": {
    "kernel-mouse-move": {
      "command": "C:/path/to/KMM/target/release/kernel-mouse-move.exe",
      "args": []
    }
  }
}
```

Replace the placeholder with your absolute executable path. On macOS/Linux use
`/path/to/KMM/target/release/kernel-mouse-move` without `.exe`. The client owns the
local stdio connection; there is no HTTP service or required command-line flag.
Stdout carries MCP traffic and diagnostics go to stderr.
If OS input initialization fails, the MCP handshake still works; tools return the
stored initialization error. Check desktop access and permissions, then restart
the server after correcting the problem.

See the [official Claude Code MCP setup guide](https://code.claude.com/docs/en/mcp).
On macOS/Linux, use the executable path without `.exe` in either CLI command or
configuration. Do not share a machine-specific absolute path as a portable project
configuration; each developer must point it at their own build.

In either client, begin with: **"Use kernel-mouse-move to report my cursor position
and screen dimensions."** Then try a move within the reported bounds. The client
may request tool approval according to its own permissions settings.

The server negotiates MCP versions rather than detecting client names. Tool inputs
use object schemas; results include structured JSON and equivalent JSON text for
clients that consume text content. Automated tests check protocol behavior, not
authenticated model sessions in either CLI.

Local integration checks used Claude Code 2.1.306 (registration and MCP health
check: connected) and Codex CLI 0.163.0 (registration and configuration inspection).
These checks used temporary settings and did not register the server in your
normal client configuration. Model-driven mouse actions still need manual testing
in both clients.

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
with per-monitor DPI awareness on the input thread; desktop behavior remains
unverified. Enigo 0.6.1 on macOS mixes display dimensions in physical pixels with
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
Disconnecting the client, stopping the server, or pressing Ctrl+C when launched in
a terminal stops remaining scheduled input, including queued work on shutdown.
Input already sent cannot be undone; cancellation is checked between motion updates
and individual wheel steps. An OS input call already in progress must finish first.
Moving the physical mouse is **not** a pause signal: stop the client/server to regain control.

Windows UIPI and privilege boundaries may prevent input into elevated applications.
This project does not bypass them. There are no kernel drivers, protection/evasion
guarantees, multi-monitor control, dragging, keyboard input, screenshots, or HTTP transport.

## Validation

CI runs formatting, Clippy, tests, and a release build on Windows, macOS, and Linux:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
cargo build --release --locked
```

Default automated tests use fake input and require no desktop. They do not establish
real desktop compatibility. The stdio integration tests also check legacy and
current MCP initialization, ping, discovery, input-schema shape, and clean EOF.
Before using real automation, test in a disposable
scratch window on the primary display:

- In both Claude Code CLI and Codex CLI, confirm `/mcp` lists all four tools and
  the position query returns usable dimensions before trying mutations.
- Read position and dimensions; check edges and primary-display bounds.
- Move across the display; inspect curvature, easing, exact endpoint, and explicit duration.
- Check left, right, and middle clicks using harmless targets.
- Check vertical and horizontal scrolling with both signs and zero.
- Cancel a long move; check disconnect and Ctrl+C stop subsequent movement and queued input.
- Verify coordinates at your Windows DPI/display scaling; on macOS test only an
  unscaled single display (scaled/Retina displays are unsupported).
- Submit invalid coordinates, duration, button, axis, and scroll amount; confirm no input.
- Move the cursor off the primary display if available; verify mutations fail and queries work.
- Close the client/server and confirm input stops; reconnect and verify normal operation.
