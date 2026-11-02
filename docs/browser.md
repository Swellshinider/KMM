# Windows desktop and browser interaction

[Documentation index](../README.md#documentation) · [Pending work](agents/specification.md#pending-deliveries)

The optional browser mode observes Chrome/Edge over the Chrome DevTools Protocol
(CDP), then moves and clicks with the existing Enigo OS backend. It does not use
CDP input, DOM `click()`, or a browser library's synthetic click helper.

The browser path supports Windows, one dedicated browser window and the main
document. The browser's complete content area must lie on a single monitor, which
may be any connected monitor; KMM refuses windows spanning two monitors because Chrome
has one device pixel ratio per window. Iframes, pinch zoom, device emulation, drag and
drop, and arbitrary key presses remain outside this delivery.

## Desktop window tools

Example capture of the disposable evaluation page:

![Native window capture of the disposable browser evaluation page](images/window-capture.png)

Enable desktop tools with `--desktop`, or use `--browser-cdp-port PORT` to enable
both desktop and browser tools. Neither option changes the default four mouse
tools. Desktop tools are Windows-only and work over stdio or loopback HTTP.

1. Call `list_windows({})`. It returns `windows` with opaque `window_id`, title,
   executable basename, PID, physical `bounds`, `monitor` (device name), DPI,
   `minimized`, `foreground`, `single_monitor`, and `on_primary` metadata.
   `single_monitor` is true when the window is not minimized and lies wholly on its
   monitor; capture and browser clicks require it. Minimized windows are included;
   hidden, tool, and DWM-cloaked windows are excluded. Call `list_monitors({})` for
   each monitor's `bounds`, `work_area`, `primary`, `dpi`, and `scale`, plus the
   `virtual_desktop` rectangle. Bounds use virtual-desktop pixels, so monitors left
   of or above the primary have negative coordinates.
2. Choose the intended window and call `activate_window({"window_id":"..."})`.
   KMM restores a minimized target when permitted, attempts supported Windows
   activation, and verifies the exact foreground window within two seconds.
   Windows may deny activation or access across privilege boundaries; a failure
   does not send a click. Activation and mouse operations share the input worker.
3. Request `capture_window({"window_id":"..."})` when visual context is needed.
   For a bounded crop, add `"region":{"x":30,"y":160,"width":64,"height":64}`.
   Region coordinates are physical pixels relative to the captured window.

Window IDs belong to the running KMM instance. They are invalidated when the
window is destroyed, becomes ineligible, or its native/process identity changes; titles are never
used to choose a replacement. A stale ID must be replaced through a new listing.
Each action receives its target explicitly; there is no remembered session selection.

If the selected window spans two monitors (`single_monitor` is false), or you
want it on the primary display, call
`move_window_to_primary({"window_id":"..."})` before capture or mouse input.
It restores minimized/maximized windows and requests a move to the primary display
without clicking or requesting a resize. The operation shares the input worker,
cancellation, and a two-second deadline including queue time. Windows may adjust
dimensions during a DPI transition; read the returned bounds or list again before
mapping points. Oversized windows are refused rather than resized automatically.
This relocates a window; it is not needed for a window already wholly on one monitor.

Capture returns an MCP `image/png` image and matching JSON metadata in structured
content and text. Metadata includes `window_id`, `captured_at_unix_ms`,
`frame_system_relative_100ns`, physical `desktop_x`/`desktop_y`, `crop`, full-window
`source_width`/`source_height`, output `width`/`height`, `monitor`, `dpi`, and
`scale_x`/`scale_y`. Map an image point with
`desktop_x + image_x * scale_x` and `desktop_y + image_y * scale_y`.

Windows Graphics Capture captures the selected window even when another window
covers it. It requires Windows 10 version 1903+ and supported graphics hardware.
The normal Windows capture border remains enabled. Capture does not activate or
restore a window, and refuses minimized, stale, unsupported, or changing targets.
Protected or unavailable content is reported when detectable; capture cannot prove
that every application rendered useful content. No cached image or desktop-pixel
fallback is returned. Screenshots may contain the target's visible field contents;
the structured-observation field exclusion does not apply to images.

The full window must lie on one monitor. Source buffers are limited to
64 MiB; output is proportionally reduced to a longest edge of 1600 pixels and PNG
output is limited to 2 MiB. An oversized image requires a smaller region. One
capture runs at a time on a worker separate from input, with a two-second deadline
and cancellation. A screenshot records a past frame, never current focus or
permission to click. Native click guards still run immediately before OS input.

## Start a dedicated browser

Build KMM, then run a loopback-only server for the disposable page in a separate
terminal. Python's standard-library server is sufficient; it is only a fixture
server, not part of the MCP transport:

```powershell
cargo build --release --locked
python -m http.server 8765 --bind 127.0.0.1 --directory tests/fixtures/browser
```

From the repository root, open a fresh profile in a visible Chrome window:

```powershell
$browserProfileDirectory = Join-Path (Resolve-Path .\target).Path ('kmm-browser-' + [guid]::NewGuid().ToString('N'))
Start-Process -FilePath 'C:\Program Files\Google\Chrome\Application\chrome.exe' -ArgumentList @(
    "--user-data-dir=`"$browserProfileDirectory`"",
    '--remote-debugging-address=127.0.0.1',
    '--remote-debugging-port=9222',
    '--no-first-run',
    '--no-default-browser-check',
    '--new-window',
    'http://127.0.0.1:8765/'
) -WindowStyle Normal
```

For Edge, replace the executable with its installation path, commonly
`C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe`.
Keep this window entirely on one display. Discover its window ID and use
`activate_window` to focus it before observation and clicks. Do not attach a
personal profile. Chrome requires a non-default user-data directory for remote
debugging. [Chrome remote-debugging changes](https://developer.chrome.com/blog/remote-debugging-port)

Start KMM with either transport:

```powershell
.\target\release\kernel-mouse-move.exe --browser-cdp-port 9222
.\target\release\kernel-mouse-move.exe --http --browser-cdp-port 9222
```

The first command speaks stdio; the second serves the usual
`http://127.0.0.1:3789/mcp`. Only the integer CDP port is configurable; discovery
and WebSocket connection must remain on `127.0.0.1` at that port. The HTTP MCP
Host/Origin checks and lack of CORS are unchanged. The fixture never calls MCP
from browser JavaScript. CDP is a privileged local interface; close this dedicated
browser when done. KMM does not own or close it.

Desktop and browser modes register **Ctrl+Alt+F9** globally. It stops active and queued mouse
work and disables further input until KMM is restarted, including the original
mouse tools. If registration fails, that mode fails to start. Ctrl+C and MCP
cancellation still work. Moving the physical mouse is not a stop signal. Read-only
browser observation can continue after the emergency stop; mouse queries require
the stopped worker and will fail until restart.

The Windows-only dependencies are `chromiumoxide` for the CDP connection lifecycle,
`futures-util` for its event stream, and `reqwest` for bounded loopback discovery
without proxies or redirects. `reqwest` is already a transitive dependency of
`chromiumoxide`; declaring it directly replaces a custom HTTP parser. These do not
replace Enigo or add a second input mechanism. Desktop capture uses direct
`windows` bindings for native Windows Graphics Capture and image encoding; this
crate was already present transitively in the dependency lockfile.

## Tools

`observe_browser({"query": "optional name or text"})` identifies the focused tab
and returns `window_id`, tabs, `current_tab`, `document_id`, `elements`, `truncated` and
`metrics`. Each element has `element_id`, accessible `role` and `name`, compact
`text`, `disabled`, `editable` and CSS `bounds`. Controls and status regions are
included; input values are not. URLs omit credentials, query strings and fragments.

The result contains at most 50 elements, names of at most 160 characters and texts
of at most 300 characters. `truncated` indicates omitted information. The optional
query is limited to 300 characters. Element references remain bound to their
observed node and document. Navigation or replacement invalidates them; KMM never
silently resolves an old reference to a replacement with similar text.

Queries prioritize accessible-name matches anywhere in the AX candidates. Matching
text that differs from the accessible name is limited to the first 50 candidates;
`truncated` signals that the result may be incomplete.

After observing the fixture, use the returned references:

```json
{
  "window_id": "<window_id>",
  "tab_id": "<current_tab>",
  "element_id": "<Increment counter element_id>",
  "expect": {
    "element_id": "<Counter element_id>",
    "text": "Count: 1"
  }
}
```

Pass that object to `click_element`. Its required `window_id` must identify the
dedicated window belonging to the connected CDP browser process. Clients using
the previous click schema must add this field; KMM does not infer or activate a
window during a click. The expected text is an exact comparison
after whitespace normalization and must not already match before the click.
The action deadline is ten seconds, including queueing, preflight, movement and
confirmation. Each response separates:

| Field | Meaning |
| --- | --- |
| `command: not_sent` | No click was sent; preparatory movement may have occurred. |
| `command: sent` | OS press and release calls succeeded. |
| `command: unknown` | Partial execution or an interruption leaves dispatch uncertain. |
| `event: received` | A trusted browser click was observed on the target. |
| `event: unobserved` | The observer did not establish receipt; this does not prove absence. |
| `result: confirmed` | The click was observed and the expected text was subsequently present. |
| `result: unconfirmed` | The expected result was not established. |

`attempt_id`, `movement`, `reason` and `metrics` provide diagnostics. `movement`
means preparatory movement was attempted and may have been emitted, including a
partially completed or refused move; it does not certify browser receipt. A timeout,
lost connection or uncertain dispatch **never repeats the click**. Observe the
current state before deciding on another action. Even a known received click with
an unconfirmed result is not safe to retry automatically. Already-sent input cannot
be undone; defensive button release is retained.

The native worker holds the transaction throughout preflight and confirmation.
All sessions and both old/new tools share its one-waiter queue. Session deletion,
request cancellation, shutdown and transaction drop stop the remaining work.
HTTP connection loss by itself retains the lifecycle limitations documented in
[the transport guide](setup.md#lifecycle-differences-from-stdio).

## Tabs, navigation, fields and scrolling

`select_tab`, `navigate`, `fill_field` and `scroll_element` use OS input only, like
`click_element`. Each requires `window_id` and `tab_id`, holds the input lease for at
most ten seconds, and is stopped by cancellation, session deletion or Ctrl+Alt+F9.
Keys are sent only while the bound browser window is in the foreground and unchanged,
and only from a closed set (Ctrl+A, Ctrl+L, Ctrl+PageDown, Enter, Delete and text).
Results report `command` (`not_sent`, `sent`, `unknown`) separately from `result`
(`confirmed`, `unconfirmed`). Input that may have been delivered before a failure is
`unknown`. **Nothing is ever retried automatically**; observe again first.

| Tool | What it does | Confirmed when |
| --- | --- | --- |
| `select_tab` | Presses Ctrl+PageDown until `tab_id` is the focused tab (at most one full cycle). | The requested tab is focused. An already current tab sends nothing. |
| `navigate` | Presses Ctrl+L, checks the page lost focus, types an `http://` or `https://` URL, presses Delete and Enter. | The tab shows a new document at the requested scheme, host, port and path. |
| `fill_field` | Clicks a text-like `input` or `textarea`, checks it is focused, presses Ctrl+A and types the text. | The field value equals the text. |
| `scroll_element` | Moves over the nearest scrollable ancestor of an element (or the page) and turns the wheel. | A trusted wheel event arrived and the scroll offset changed. |

Details that matter when using them:

- `navigate` refuses other schemes (`file:`, `javascript:`, `data:`, `chrome:`), whitespace
  and control characters before sending anything. A new document expires every earlier
  element reference. Redirects, a default port written out, or autocomplete that changes
  the address leave the result `unconfirmed`; the address bar may still hold typed text.
- `select_tab` presses the shortcut once per tab and re-checks which tab is focused
  after each press, so tabs it passes stay switched. Tab order is not assumed.
- `fill_field` never returns or logs the text. The result has `value_matches` and the
  value `length`, and observations still exclude field values. Password fields are
  allowed under the same rule. Read-only, disabled and `contenteditable` targets,
  selects, checkboxes and text containing control characters (including newlines) are
  refused. An empty `text` clears the field. Screenshots can still show field contents.
- `scroll_element` takes `amount` from -100 to 100 (not zero; positive is down or right)
  and an `axis`. It refuses a target with nothing to scroll, one already at its limit in
  that direction, or one where a different scrollable area is under the pointer. The
  result gives `before` and `after` offsets. Elements move when the page scrolls, so
  observe again before the next action; element references stay valid.
- Calibration, window binding and the pointer checks are the same as for clicks, so
  `fill_field` and `scroll_element` need a calibrated window geometry too.

## Coordinates and checks

The first click in a new window geometry calibrates on the local fixture before
pressing anything. KMM moves to three separated positions and compares native
cursor readings with browser pointer events. The allowed residual is two physical
pixels per axis. This is an acceptance tolerance, not an assertion of demonstrated
precision on every setup.

Calibration requires the fixture's loopback origin and evaluation marker. Its
result is reused only while the native geometry, viewport dimensions and DPR
remain unchanged. A different geometry must first be calibrated on the fixture.
Every final target movement still checks browser pointer coordinates and target
receipt before pressing.

The mapping uses a unique `Chrome_RenderWidgetHostHWND`, its physical origin and
dimensions, and CSS coordinates multiplied by DPR once. It does not estimate the
browser toolbar height. That Chromium HWND is an internal implementation detail:
missing, ambiguous or incompatible geometry is refused rather than guessed.
[Chromium content HWND implementation](https://chromium.googlesource.com/chromium/src/+/HEAD/content/browser/renderer_host/legacy_render_widget_host_win.cc)

Before movement and pressure, checks cover the browser process, foreground window,
bounds of the content window's monitor, native window at the target, document identity, viewport,
element visibility/enabled state, DOM hit testing and stable bounds across two
animation frames. Hover changes trigger another validation. A remaining race
exists between the final check and OS input; this delivery cannot make arbitrary
desktop applications atomic.

## Measurement and evaluation

Metrics report total latency and action stage timings, one MCP call per tool
invocation, explicit KMM CDP commands issued by response time, and serialized
observation bytes. Stage timings are omitted when that stage has not completed;
an interrupted movement is not reported as a measured zero-millisecond movement.
CDP counts exclude chromiumoxide's internal connection/setup
commands and any asynchronous cleanup after an interrupted response. Bytes are not
token counts; no tokenizer or model-specific conversion is assumed. Calibration
makes the first click slower than a click reusing the mapping.

The hybrid observation strategy uses accessibility for roles/names, then DOM for
geometry and hit testing. An accessibility tree can miss custom interactive
regions; DOM structure can be verbose and does not itself convey visual meaning.
Images are useful for canvas, unlabelled visual controls and ambiguous layouts,
but add image processing and model cost. This version measures the structured
path; it does not claim a measured latency or token advantage over image methods.
[CDP Accessibility](https://chromedevtools.github.io/devtools-protocol/tot/Accessibility/)

Run the opt-in desktop evaluation with Node 24+:

```powershell
cargo build --locked
node tests/browser_eval.mjs --self-test
node tests/browser_eval.mjs --browser chrome --transport both
node tests/browser_eval.mjs --browser edge --transport both
```

The runner serves the fixture on loopback, opens only its own disposable profile
and scratch window, drives KMM over real MCP, and closes its owned processes.
`--transport both` runs each transport with a fresh browser/profile, scratch
window, and report; it does not transfer a focused window between KMM instances. It
matches windows by the exact owned browser PID obtained from CDP, then tests
discovery and activation from another application's foreground. Capture checks
validate PNG dimensions and coordinate metadata, compare a target crop before and
after a magenta scratch window covers it, and confirm capture preserves focus.
It also checks minimized capture refusal/restoration, wrong-window binding,
foreground loss before a click, and destroyed window references. Profiles and JSONL
reports remain in `target/browser-eval/`. The fixture records pointer/click
timestamps, coordinates, targets, `isTrusted` and counter changes. Tests cover
successful and delayed results, overlays, disabled/moving/replaced/removed
targets, navigation, hover changes and a missing result without retry. Lifecycle
checks cancel an action during movement over both transports and delete an HTTP
session during movement, checking that no pressure occurs and subsequent input stops.

The earlier browser-only delivery was validated on Windows 11 (build 26200), Chrome
155.0.8059.85, a 2560x1440 primary display, browser DPR 1.25 and two connected
monitors. The release executable passed 35 desktop scenarios: 17 over stdio and
18 over HTTP, including repeated clicks, field-content exclusion, cancellation
and session deletion. These are scripted trials, not model-driven or human-input
comparisons.

The current release executable passed 47 Chrome scenarios: 23 over stdio and 24
over HTTP, with fresh disposable profiles per transport. These include all six new
window/capture scenarios per transport and the required click `window_id`. PNG
dimensions, crop mapping, covered-target pixels, and unchanged capture focus were
checked by the runner; a saved full fixture screenshot was inspected visually.
See the [current validation evidence](development.md#windows-desktop-delivery-2026-10-25)
for the exact command, report locations, desktop-only startup checks, and remaining
manual acceptance work.

In the earlier browser-only evaluation, installed Edge was intercepted by
MSEdgeRedirect before creating a profile or CDP endpoint. The current Edge attempt
also failed to reach a disposable debugging endpoint within the runner deadline,
but its cause was not established. Edge desktop behavior remains unverified; no
system configuration was changed to bypass the failure. Physical hotkey activation,
125% page zoom, other Windows display scales, focus loss during pressure,
forced activation denial, protected capture, secondary monitors on other sides or beyond two monitors (see the multi-monitor acceptance in the specification), and cancellation after pressure still need manual
desktop checks. Coordinate refusal and shutdown paths have deterministic unit
tests. macOS and Linux builds were not run locally; their existing CI jobs remain.

Enigo uses `SendInput` on Windows. This mechanism is independent of the curved
trajectory: an OS observer can inspect injected-event flags and extra information.
`SendInput` acceptance does not establish browser receipt, and browser `isTrusted`
does not prove physical-device or human origin. This version records it without
classifying users. [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput),
[native event flags](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-msllhookstruct),
[DOM isTrusted](https://dom.spec.whatwg.org/#dom-event-istrusted)

Human samples, native input-hook capture, trajectory distributions and false-positive
analysis remain unimplemented. The current motion planner is unchanged.
