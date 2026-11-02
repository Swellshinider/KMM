# Development and validation

[Documentation index](../README.md#documentation)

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

The capture backend pins `GraphicsCapture.dll` for the KMM process lifetime so
late runtime callbacks cannot execute unloaded code. Individual frames, pools,
sessions, and image buffers are still released per request. Revisit this workaround
when the affected Windows capture runtime no longer needs it; see the explanatory
comment in [the capture backend](../src/capture.rs).

### Windows desktop delivery (2026-10-25)

The subsequent `move_window_to_primary` addition passed 73 automated tests, Clippy,
and a release build. A live KMM HTTP trial moved a selected window from secondary
to primary, re-read its changed DPI/bounds, activated it, and confirmed the result
of a requested click by a fresh window capture. A separate Codex CLI native MCP
call to `get_mouse_position` succeeded against the shared HTTP server. The earlier
47-scenario browser run below predates this additional window tool.

On this Windows checkout, `cargo test --all-targets --locked` passed all 72 tests,
`cargo clippy --all-targets --locked -- -D warnings` passed, and
`cargo build --release --locked` passed. The evaluation runner's `--self-test`
and JavaScript syntax check also passed. These automated checks do not replace
the disposable desktop scenarios below.

Use the release executable for the current desktop evaluation:

```powershell
node tests/browser_eval.mjs --browser chrome --transport both --binary target/release/kernel-mouse-move.exe
```

That command passed all 47 Chrome desktop scenarios: 23 over stdio and 24 over
HTTP, each with a fresh disposable profile. The six new scenarios per transport
cover owned-window discovery/activation, native PNG/crop metadata, covered-window
pixel preservation without focus change, minimized capture refusal/restoration,
wrong-window binding and pre-click focus loss, and destroyed references. Existing
verified-click and cancellation scenarios also passed. Local reports are
`target/browser-eval/run-2Lm2Au/results.jsonl` (stdio) and
`target/browser-eval/run-q7WxlM/results.jsonl` (HTTP); these artifacts are ignored
and are not distributed with the repository. A saved full fixture screenshot was
also inspected visually.

A separate release `--desktop` smoke check, without CDP, passed over stdio and
HTTP: it exposed the expected seven tools and rejected unknown activation/capture
window IDs. This scripted smoke check is separate from the 72 automated tests.

The current Edge attempt timed out before its disposable debugging endpoint was
available. No KMM browser-tool trials ran for Edge, and this attempt does not
establish the cause of startup failure.

These are scripted local trials, not model-driven acceptance. Forced activation
denial, focus loss during pressure, protected/unavailable capture, secondary-monitor
refusal, other display scales, page zoom, cancellation after pressure, and physical
Ctrl+Alt+F9 activation remain unverified. macOS/Linux builds were not run locally;
their existing CI jobs remain the cross-platform checks.

### Multi-monitor delivery (2026-10-30)

Automated: 72 unit tests plus 7 integration tests, Clippy with warnings denied, and
`cargo fmt --check` passed. They cover negative-origin and gapped desktops with a
simulated mouse, windows wholly inside or spanning secondary monitors on each side,
browser geometry bound to a secondary monitor rectangle, the virtual-desktop
`SendInput` normalization round trip, and a live check that `list_monitors` matches
the Windows virtual-screen metrics on the development machine.

Scripted: the primary-monitor Chrome evaluation (`--transport both`, debug build)
passed 47 scenarios (23 stdio, 24 HTTP), the same as before this change, so the
single-monitor path did not regress.

Real hardware (2 monitors: 2560x1440 primary at 125% and a 1080x1920 portrait
secondary at 100% whose origin is `-1080,0`), driven over real MCP on stdio with
ad hoc scripts that are not committed:

- 18 moves to the centre, all four corners, and cross-monitor travel in both directions
  landed on the exact requested pixel, including the secondary's `(-1080,0)` and
  `(-1,1919)` corners. The `SendInput` normalization is exact on this layout.
- Targets one pixel outside the desktop, and points in the empty area below the
  primary (inside the rectangle, on no monitor), were rejected without moving.
- With a disposable Chrome started on each monitor in turn: activation, capture
  (image-to-desktop mapping equals the window bounds), observation, a confirmed
  `click_element`, and a second click reusing calibration all passed. Straddling the
  monitor edge made `single_monitor` false, capture and click refused (`not_sent`),
  and moving the window to the other monitor (a DPI change in both directions)
  recalibrated and produced confirmed clicks. The cursor started on a different
  monitor than the target for those cross-monitor clicks.

**Not verified:** a secondary monitor to the right of, above, or below the primary; three
or more monitors; changing the display layout or scale while running; Edge; page zoom.
The browser evaluation runner's first trial (activating its own scratch window from
another application) was denied by Windows on later runs, on the primary monitor
as well, so it is not a multi-monitor result. Its first run passed 47 of 47; the
cause of the later denials was not established (a 200 s foreground lock after
injected input was suspected, but a run after 205 s of idle still failed). The
secondary-monitor scenarios above were therefore run with a separate script instead
of `--window-position`.

### Browser actions delivery (2026-11-01)

Added `select_tab`, `navigate`, `fill_field` and `scroll_element` (OS keyboard and wheel
only) plus keyboard support in the input worker. On this Windows checkout
`cargo test --all-targets --locked` passed 89 tests (82 unit, 4 HTTP, 3 stdio),
`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` and
`cargo build --release --locked` passed, and the runner's `--self-test` and syntax
check passed. These use fake input and no desktop. They cover the key sequences,
Ctrl release after a failed chord, refusal when the window check fails, cancellation
between typed characters, control characters in text, URL validation and page
matching, and the tool schemas (strict inputs, text and URL bounds, result states, no
text field in the fill result).

Real desktop: after a first stdio run that stopped at a runner assertion comparing
floating-point scroll offsets exactly (now a tolerance), and several runs that Windows
denied window activation in the first scenario (as recorded for the multi-monitor
delivery above, while the machine had no user input for hours), the release executable
passed `node tests/browser_eval.mjs --browser chrome --transport both` once input had
been given at the machine: 29 of 29 scenarios over stdio and 30 of 30 over HTTP, each
with a fresh disposable profile. They are the earlier 23 plus: tab selection (including
an unknown tab and an already current tab sending nothing), navigation requirements
(non-current tab, seven refused addresses, no document change), navigation to a new
document with stale references afterwards, field entry (text, replacement, clearing,
a password with non-ASCII characters, trusted input events, no content in observations
or results, refused read-only/checkbox/button/control-character/overlong targets),
scrolling (list and page, trusted wheel events, reported offsets matching the page,
refusals at a limit, without overflow and for zero), the combined flow, and on HTTP
session deletion during movement. Reports are `target/browser-eval/run-jWA7vB/results.jsonl`
(stdio) and `run-8G4aHo/results.jsonl` (HTTP); they are ignored and not distributed. A
search of both for the typed texts found none.

Not verified: Edge; address-bar autocomplete and search-versus-URL behavior in other
browser versions or locales; IME text entry; cancellation while typing and focus loss
between key presses on a real browser; `select_tab` with three or more tabs; typed text
much longer than the fixtures use; a secondary monitor or other display scales; page
zoom. macOS and Linux builds were not run locally; their CI jobs remain.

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

## Reviewing changes

For the window/screenshot delivery, run the [browser evaluation](browser.md#measurement-and-evaluation)
against the current build over both transports. Inspect the saved native window
and covered-region PNGs and their coordinate metadata. The runner owns its scratch
window and disposable browser profile; it must not activate, cover, or close a
personal application. Force-denied activation, protected capture, focus loss
during pressure, and physical emergency-hotkey behavior still require controlled
manual checks. Earlier browser-only trial counts do not establish these new tools
or the required click `window_id` passed desktop testing.

Use the existing Rust architecture and locked dependencies. Validate functional
changes with the narrowest relevant checks, then the wider checks above when
needed. Browser desktop trials are opt-in and must use a disposable local page.
Separate simulated input tests, scripted desktop trials, and model-driven checks
when reporting evidence. An unconfirmed action must not be retried automatically.

Create a dedicated branch before changes on main. Explain the behavior and
validation in the pull request, open it with `gh`, and obtain user authorization
before opening or merging it. Do not bypass branch protection or required checks.
Explicit authorization already given for a task remains valid.
