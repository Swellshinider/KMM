# Development and validation

[Documentation index](../README.md#documentation) · [Contributing](contributing.md)

## Validation

CI runs formatting, Clippy, tests, and a release build on Windows, macOS, and Linux:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
cargo build --release --locked
```

The browser evaluation runner (`tests/browser_eval.mjs`) needs Node 24+.

Default automated tests use fake input and require no desktop. They do not establish
real desktop compatibility. The stdio integration tests also check legacy and
current MCP initialization, ping, discovery, input-schema shape, and clean EOF.
The HTTP tests drive an in-process server with fake input through the official rmcp
client (initialize, discovery, all four tools, a shared busy-aware worker, explicit
cancellation, session deletion, shutdown) and check Origin/Host rejection, no CORS,
and loopback-only binding. Binary tests cover `--help`, invalid arguments, an
occupied port, and an MCP handshake with the real HTTP binary that only lists tools.

The capture backend pins `GraphicsCapture.dll` for the KMM process lifetime so
late runtime callbacks cannot execute unloaded code. Individual frames, pools,
sessions, and image buffers are still released per request. Revisit this workaround
when the affected Windows capture runtime no longer needs it; see the explanatory
comment in [the capture backend](../src/capture.rs).


## Validation status

Evidence is kept in three classes: **automated** (fake input, no desktop), **scripted
desktop** (a script acting as the MCP client against real input), and **model-driven**
(an AI client calling the tools). Nothing below is model-driven except one partial
Cindy case. Cargo checks, the evaluation runner's `--self-test` and a JavaScript syntax
check pass on the Windows development machine; macOS and Linux are covered only by CI.

### Automated tests

Unit, HTTP and stdio tests use fake input. They cover negative-origin and gapped
desktops, windows wholly inside or spanning secondary monitors, browser geometry bound
to a monitor rectangle, the virtual-desktop `SendInput` normalization round trip,
keyboard sequences, modifier release after a failed chord, refusal when the window
check fails, cancellation between typed characters, URL validation and page matching,
and tool schemas (strict inputs, text and URL bounds, result states, no text field in
the fill result). One test checks that `list_monitors` matches the Windows
virtual-screen metrics on the development machine. They do not establish real desktop
compatibility.

### Scripted desktop trials

Run the release build against a disposable Chrome profile:

```powershell
node tests/browser_eval.mjs --browser chrome --transport both --binary target/release/kernel-mouse-move.exe
```

The runner passed all scenarios over stdio and HTTP, each with a fresh disposable
profile: owned-window discovery and activation; native PNG and crop metadata;
covered-window pixels preserved without a focus change; minimized capture refusal and
restoration; wrong-window binding and pre-click focus loss; destroyed references;
verified clicks and cancellation; tab selection (unknown and already-current tabs send
nothing); navigation requirements, seven refused addresses and stale references after a
new document; field entry (text, replacement, clearing, a non-ASCII password, trusted
input events, no content in observations or results, refused read-only, checkbox,
button, control-character and overlong targets); scrolling (list and page, trusted
wheel events, offsets matching the page, refusals at a limit and for zero); the combined
flow; and, on HTTP, session deletion during movement. Reports are written to
`target/browser-eval/run-*/results.jsonl`, which is ignored and not distributed; a
search of them for the typed texts found none. A release `--desktop` smoke check
without CDP exposes the expected desktop tools over both transports and rejects unknown
window IDs.

Mouse tools were also driven over stdio and HTTP by scripts against a disposable
WinForms window that records the input it receives (2560x1440 primary at 125%):
single left, right and middle clicks; vertical and horizontal scroll with `2`, `-2`
and `0`; exact endpoints at the corners and a timed move; invalid calls rejected
without moving the pointer; MCP cancellation (both transports), session `DELETE` (HTTP)
and stdin close (stdio, exit code 0) during a move all stopped input; Ctrl+C during a
move was checked over HTTP only, on a separate instance, with a scripted client and a
test terminal; sampled HTTP moves showed a curved, eased path; an `Origin` header got 403. `move_window_to_primary` was checked
live over HTTP (move, re-read DPI and bounds, activate, confirm a click by capture),
and a Codex CLI native call to `get_mouse_position` (read-only, not model-driven acceptance)
succeeded against the shared server.

Windows sometimes denied the runner's window activation after hours without user input
(a 200 s foreground lock was suspected but not established). Giving input at the machine
let the run pass; a run after 205 s of idle still failed, and the denials also happened
on the primary monitor, so they are not a multi-monitor result. The secondary-monitor
scenarios below were therefore run with a separate script instead of `--window-position`.
Treat a denial as a Windows condition to diagnose, not a KMM result.

### Real multi-monitor hardware

One layout: a 2560x1440 primary at 125% and a 1080x1920 portrait secondary at 100%
whose origin is `-1080,0`, driven over stdio by ad hoc scripts that are not committed.

- Moves to the centre, all corners and across monitors in both directions landed on
  the exact pixel, including `(-1080,0)` and `(-1,1919)`.
- Targets one pixel outside the desktop and points inside the rectangle but on no
  monitor were rejected without moving.
- With Chrome on each monitor in turn: activation, capture (mapping equals window
  bounds), observation, a confirmed `click_element` and a second click reusing
  calibration passed. Straddling the edge made `single_monitor` false and capture and
  click refused (`not_sent`); moving the window between monitors (DPI change both ways)
  recalibrated and produced confirmed clicks, with the cursor starting on another monitor.

### Not verified

- Edge (an earlier attempt timed out before its debugging endpoint appeared; the cause
  was not established), page zoom, and other display scales.
- A secondary monitor right of, above or below the primary; three or more monitors;
  changing layout or scale while running.
- Forced activation denial, protected or unavailable capture, focus loss during
  pressure, cancellation after pressure, physical Ctrl+Alt+F9, Ctrl+C over stdio in a
  terminal, and Ctrl+C with queued desktop input.
- Address-bar autocomplete and search-versus-URL behavior in other browser versions or
  locales; IME text entry; cancellation while typing and focus loss between key presses
  on a real browser; `select_tab` with three or more tabs; typed text much longer than
  the fixtures use.
- Easing and curvature by visual inspection over stdio, and model-driven calls in any
  MCP client beyond the Cindy case below.

### Cindy

- Registering the `custom_kmm` server in Cindy was confirmed in its UI.
- A new Claude session inside Cindy called `mcp__custom_kmm__get_mouse_position`
  natively and received `x` 935, `y` 229, `width` 2560, `height` 1440. This covers
  that one read-only call; a later query after a server restart also succeeded.
- Native movement attempts stopped with `Cindy could not approve this tool call: timeout`,
  a Cindy approval timeout, not a demonstrated KMM failure. Native clicks and scrolling
  were not executed and are **not** claimed to have passed.
- A test using Cindy's Codex harness failed with `HARNESS_MCP_NOT_READY`
  (`engineState` `not-mounted`) before any tools were exposed. This is not attributed
  to a confirmed KMM bug.

## Manual checklist

Before using real automation elsewhere, or to repeat or extend these checks, test in
a disposable scratch window on the primary display:

- In both Claude Code CLI and Codex CLI, confirm `/mcp` lists the expected tools and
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

## Testing as an MCP client

KMM is an MCP server. Whoever implements a change, human or AI assistant, verifies it
by using the server as a client would, not by asking someone else to try it:

1. Build the release executable and run the checks in [Validation](#validation).
2. Start KMM over stdio (`kernel-mouse-move.exe [--desktop | --browser-cdp-port PORT]`)
   or HTTP (`--http`), and drive it through MCP: `initialize`, `tools/list`, then
   `tools/call` for each changed tool, including refusals and cancellation.
3. For desktop and browser tools, run the [browser evaluation](browser.md#measurement-and-evaluation)
   on both transports. It is an MCP client that owns a disposable browser profile and
   scratch window. The assistant runs it and reads the saved JSONL and images.
4. Report the evidence separately as simulated, scripted desktop, or model-driven, and
   say exactly what could not run and why. Do not tell the user to run the trials unless
   Windows refuses the run in this session (for example foreground activation denied)
   and the assistant has retried and diagnosed it first; then give the exact command.

The runner moves the real cursor and sends real keys on the machine it runs on, but only
into its own disposable windows; the input worker refuses keys when the bound browser
window is not in the foreground. Ctrl+Alt+F9 stops KMM input.

