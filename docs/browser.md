# Browser interaction and evaluation

[Documentation index](../README.md#documentation) · [Pending work](agents/specification.md#pending-deliveries)

The optional browser mode observes Chrome/Edge over the Chrome DevTools Protocol
(CDP), then moves and clicks with the existing Enigo OS backend. It does not use
CDP input, DOM `click()`, or a browser library's synthetic click helper.

This first delivery supports Windows, one dedicated browser window and the main
document. A second monitor can stay connected; the cursor and the complete browser
content area must be on the primary display. KMM refuses secondary-display input
and does not move the cursor back automatically. Iframes, pinch zoom, device
emulation, keyboard entry, browser navigation tools and screenshots are outside
this delivery.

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
Keep this window focused and entirely on the primary display. Do not attach a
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

Browser mode registers **Ctrl+Alt+F9** globally. It stops active and queued mouse
work and disables further input until KMM is restarted, including the original
mouse tools. If registration fails, browser mode fails to start. Ctrl+C and MCP
cancellation still work. Moving the physical mouse is not a stop signal. Read-only
browser observation can continue after the emergency stop; mouse queries require
the stopped worker and will fail until restart.

The Windows-only dependencies are `chromiumoxide` for the CDP connection lifecycle,
`futures-util` for its event stream, and `reqwest` for bounded loopback discovery
without proxies or redirects. `reqwest` is already a transitive dependency of
`chromiumoxide`; declaring it directly replaces a custom HTTP parser. These do not
replace Enigo or add a second input mechanism.

## Tools

`observe_browser({"query": "optional name or text"})` identifies the focused tab
and returns tabs, `current_tab`, `document_id`, `elements`, `truncated` and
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
  "tab_id": "<current_tab>",
  "element_id": "<Increment counter element_id>",
  "expect": {
    "element_id": "<Counter element_id>",
    "text": "Count: 1"
  }
}
```

Pass that object to `click_element`. The expected text is an exact comparison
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
primary-display bounds, native window at the target, document identity, viewport,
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

The runner serves the fixture on loopback, opens only its own disposable profile,
drives KMM over real MCP, and closes its owned processes. Profiles and JSONL
reports remain in `target/browser-eval/`. The fixture records pointer/click
timestamps, coordinates, targets, `isTrusted` and counter changes. Tests cover
successful and delayed results, overlays, disabled/moving/replaced/removed
targets, navigation, hover changes and a missing result without retry. Lifecycle
checks cancel an action during movement over both transports and delete an HTTP
session during movement, checking that no pressure occurs and subsequent input stops.

Local validation on this checkout used Windows 11 (build 26200), Chrome
155.0.8059.85, a 2560x1440 primary display, browser DPR 1.25 and two connected
monitors. The release executable passed 35 desktop scenarios: 17 over stdio and
18 over HTTP, including repeated clicks, field-content exclusion, cancellation
and session deletion. These are scripted trials, not model-driven or human-input
comparisons.

The installed Edge was intercepted by MSEdgeRedirect before creating a profile or
CDP endpoint, so Edge desktop behavior remains unverified here. No system
configuration was changed to bypass that interception. Physical hotkey activation,
125% page zoom, other Windows display scales, native overlays/focus loss,
secondary-display refusal and cancellation after pressure still need manual
desktop checks. Coordinate refusal and shutdown paths have deterministic unit
tests. macOS and Linux builds were not run locally; their existing CI jobs remain.

Enigo uses `SendInput` on Windows. This mechanism is independent of the curved
trajectory: an OS observer can inspect injected-event flags and extra information.
`SendInput` acceptance does not establish browser receipt, and browser `isTrusted`
does not prove physical-device or human origin. This version records it without
classifying users. [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput),
[native event flags](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-msllhookstruct),
[DOM isTrusted](https://dom.spec.whatwg.org/#dom-event-istrusted)

Human samples, native hook capture, trajectory distributions and false-positive
analysis remain for the next delivery. The current motion planner is unchanged.
