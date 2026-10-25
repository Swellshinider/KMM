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
