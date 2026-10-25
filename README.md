# Kernel Mouse Move

A Rust MCP server for local mouse control over stdio, or optionally over loopback
Streamable HTTP for local clients that only register HTTP servers. It reads cursor
position, moves along a gently curved path, clicks, and scrolls using supported OS
input APIs. Claude Code CLI and Codex CLI are supported integration targets from v0.1.
Movement uses smooth acceleration and deceleration; it is not a guarantee of
human-like or undetectable input. Short movements and display edges can limit curvature.

Windows also has opt-in Chrome/Edge tools for observing the current tab and
clicking a referenced element through the OS mouse with a verified text change.
Start a dedicated disposable browser separately and pass `--browser-cdp-port PORT`.
See [Browser interaction and evaluation](docs/browser.md) for setup, tool results,
coordinate calibration, emergency stop, and the disposable evaluation runner.
Without this flag, the four mouse tools and transports work as before.

## Build and connect

Install Rust stable and the platform prerequisites:

- **Windows 10+:** the MSVC Rust toolchain and Microsoft C++ Build Tools with the
  MSVC linker and Windows SDK. Windows is the primary target and the only platform
  with a manual desktop validation so far (see [Validation](#validation)).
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

Both CLI clients launch the same executable over standard MCP stdio, with no
arguments, API keys, or client-specific server flags. (For clients that can only
register an HTTP URL, see [Streamable HTTP](#streamable-http-local).) Run the client on the computer whose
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
local stdio connection; stdio mode takes no arguments and starts no HTTP service.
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
normal client configuration. Model-driven mouse actions have not been tested in
either client.

## Streamable HTTP (local)

Some desktop clients, such as Cindy, can only register an MCP server by URL. For
those, start the server yourself in HTTP mode instead of letting a client launch it:

```powershell
kernel-mouse-move --http                 # http://127.0.0.1:3789/mcp
kernel-mouse-move --http --port 4000     # another port; 0 picks a free one
kernel-mouse-move --help
```

To keep HTTP mode independent of a disposable build or test terminal, start it
from the repository root in PowerShell:

    Start-Process -FilePath (Resolve-Path .\target\release\kernel-mouse-move.exe).Path -ArgumentList '--http' -WindowStyle Hidden

This starts a separate process; it does not install a service or configure startup.
An instance attached to a temporary test terminal may stop when that terminal ends.

With no arguments the server still speaks stdio exactly as before. `--port` is only
valid with `--http`; unknown or malformed arguments exit with status 2 and print the
usage on stderr. If the port is busy the server prints `Cannot listen on
127.0.0.1:PORT: ...` and exits with status 1. After binding, it prints the real
endpoint on stderr (useful with `--port 0`), for example:

```text
Streamable HTTP MCP endpoint: http://127.0.0.1:3789/mcp
```

Stdout stays empty in HTTP mode. Leave the process running while the client uses it
and stop it with Ctrl+C.

### Registering in Cindy

Add a Streamable HTTP MCP server in Cindy's MCP settings with the URL
`http://127.0.0.1:3789/mcp` (use the port you chose, and prefer `127.0.0.1` over
`localhost`: only the IPv4 loopback address is bound). No headers, token, or API key
are needed or checked. Registration was confirmed in Cindy's UI, but Cindy's model
integration is only partly validated; see [Cindy results](#cindy-results). If Cindy
sends an `Origin` header (see below) the server refuses it.

### Security

The endpoint has no authentication. Anything that can connect to it controls your
mouse, so use it only with trusted local clients on a machine you control.

- **Loopback only.** It binds `127.0.0.1` and there is no option to bind other
  interfaces, so it is not reachable from the LAN.
- **Host check (DNS rebinding).** rmcp's default `Host` allowlist (`localhost`,
  `127.0.0.1`, `::1`) is kept: a request whose `Host` names anything else gets 403.
- **Origin check.** Requests carrying an `Origin` header get 403, with no allowed
  origins. Browsers attach `Origin` to cross-origin `POST` requests, which is how a
  web page would send MCP calls; ordinary desktop and CLI clients typically do not
  send it. There is no CORS support, so cross-site pages cannot call the endpoint. A
  client that runs inside a browser or webview and sends `Origin` will therefore be refused.
- These checks stop web pages. They do not stop a malicious program running as a
  local user, which can reach loopback and send no `Origin`.

### Lifecycle differences from stdio

All HTTP sessions share one input thread, so mouse operations from every session
run one at a time. One extra request can wait; further requests get the busy error
whichever session sent them.

Closing a client does not stop the server (over stdio, closing stdin does). What
stops input in HTTP mode:

- **MCP cancellation** (`notifications/cancelled`) stops that request's remaining input.
- **Deleting a session** (HTTP `DELETE`, which rmcp's official client sends when it
  closes) stops that session's running or queued input at once; other sessions are
  not affected. rmcp 3.7.0 by itself would let a deleted session's running handler
  continue while it drains for up to 5 s, long enough for a whole move, so KMM
  cancels it explicitly after rmcp accepts the `DELETE`.
- **Ctrl+C** stops input immediately, then shuts the HTTP server down, waiting up to
  3 s for open streams. Killing the process also stops everything.
- **A dropped connection alone** (no cancellation, no `DELETE`) does not cancel an
  in-flight request in rmcp's session mode, as far as the rmcp 3.7.0 source shows: a
  move already started runs to completion (at most 5 s) and its result is discarded.
  Idle sessions expire after 5 minutes. This case is not covered by tests.
  Requests from clients negotiating protocol `2026-07-28` are stateless, and rmcp
  cancels those when their response connection drops (also not tested here).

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
shutdown. HTTP lifecycle differs; see [Streamable HTTP](#streamable-http-local).
Input already sent cannot be undone; cancellation is checked between motion updates
and individual wheel steps. An OS input call already in progress must finish first.
Moving the physical mouse is **not** a pause signal: stop the client/server to regain control.

Windows UIPI and privilege boundaries may prevent input into elevated applications.
This project does not bypass them. There are no kernel drivers, protection/evasion
guarantees, multi-monitor control, dragging, keyboard input, screenshots, remote or
authenticated HTTP access, or HTTP transports other than loopback Streamable HTTP.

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
The HTTP tests drive an in-process server with fake input through the official rmcp
client (initialize, discovery, all four tools, a shared busy-aware worker, explicit
cancellation, session deletion, shutdown) and check Origin/Host rejection, no CORS,
and loopback-only binding. Binary tests cover `--help`, invalid arguments, an
occupied port, and an MCP handshake with the real HTTP binary that only lists tools.

### Windows desktop validation (v0.1.0, stdio)

The checks below used **stdio only**; for HTTP see
[Windows desktop validation (HTTP)](#windows-desktop-validation-http). The release executable was driven over stdio MCP by a script, with a disposable
WinForms window recording the input it received, on Windows with a 2560x1440
primary display at 125% scaling. Verified:

- Initialization, discovery of all four tools, and position/dimensions matching an
  independent desktop reading.
- One left, one right, and one middle click each produced exactly one button-up event.
- Vertical and horizontal scroll with `2`, `-2`, and `0` produced the expected wheel
  deltas (120 per step; vertical `2` scrolled down, horizontal `2` scrolled right;
  `0` produced none).
- A 1000 ms move ended exactly at (800, 650) in about 1000 ms; moves to (0, 0) and
  (2559, 1439) ended exactly there.
- Six invalid calls (out-of-bounds x, x past the width, duration below 100 ms,
  invalid button, scroll amount above 100, invalid axis) were rejected as tool
  errors and left the pointer unchanged.
- Cancelling a 5000 ms move after about 400 ms stopped it short of the target, and
  the pointer stayed put 250 ms later.
- Closing stdin during a move made the server exit with code 0 within 3 s.

Not yet verified: Ctrl+C in a terminal; easing and curvature by sampling or visual
inspection (over stdio; sampled over HTTP below); interrupting queued work on a real
desktop; macOS and Linux; multiple monitors and other DPI scale factors; and
model-driven tool calls in any MCP client (see [Cindy results](#cindy-results) for
the one partial case).

### Windows desktop validation (HTTP)

The release executable ran with `--http` at `http://127.0.0.1:3789/mcp`. A Node
script acting as a plain HTTP MCP client (28 checks, all passed) drove it against a
disposable WinForms window that recorded the input it received, on a 2560x1440
primary display at 125% scaling. This is a scripted client, not a model or a
desktop application. Verified:

- All four tools worked over HTTP; the reported dimensions were 2560x1440.
- One left, right, and middle click each registered once; vertical and horizontal
  scroll with `2`, `-2`, and `0` produced +/-240 and 0 wheel delta as expected.
- Six invalid calls were rejected and did not move the pointer; a request with an
  `Origin` header got 403.
- Endpoints (0, 0), (2559, 1439), and (400, 400) were exact.
- A 1400 ms move ended at (800, 650) after about 1414 ms. Sampled mouse-move events
  showed a maximum 42.29 px deviation from the straight line, and displacement of
  9.2 px in the first 200 ms, 103.2 px in the central stretch, and 10 px in the last
  200 ms (easing in and out).
- MCP cancellation and a session `DELETE` during a move both stopped input before the
  end of the move, and a new session then reconnected and answered a position query.

A separate HTTP instance on port 3791 was also stopped with Ctrl+C during a 5000 ms
move. The move stopped about 590 ms after it started, and the target window's last
position and event count remained unchanged 300 ms later. Port 3791 closed while
the main instance on port 3789 stayed available. This used a scripted HTTP client
and a test terminal, not Cindy. Ctrl+C with queued desktop input remains unverified.

### Cindy results

- Registering the `custom_kmm` server in Cindy was confirmed in its UI.
- A new Claude session inside Cindy called `mcp__custom_kmm__get_mouse_position`
  natively and received `x` 935, `y` 229, `width` 2560, `height` 1440. This covers
  that one read-only call.
- The native movement test stopped with `Cindy could not approve this tool call: timeout`.
  This was a Cindy approval timeout, not a demonstrated KMM code failure. Native
  clicks and scrolling were not executed and are **not** claimed to have passed.
  Another attempt also timed out awaiting approval. A later fresh native position
  query after a server restart completed successfully without a pending approval.
  The HTTP input results above come from the script, not from Cindy.
- A test using Cindy's Codex harness failed with `HARNESS_MCP_NOT_READY`
  (`engineState` `not-mounted`) before any tools were exposed. This is not attributed
  to a confirmed KMM bug.

Before using real automation elsewhere, or to repeat or extend these checks, test in
a disposable scratch window on the primary display:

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
