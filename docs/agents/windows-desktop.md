# Windows desktop delivery

[Specification index](specification.md) · [Documentation index](../../README.md#documentation)

Status: implemented. Window discovery, activation and capture passed scripted Chrome
desktop evaluation over both transports; [validation evidence](../development.md#scripted-desktop-trials)
separates those trials from simulated tests and the remaining model-driven or manual checks.

## 1. Discover and select windows

- [x] List eligible windows with title, application/process, bounds, monitor,
  minimized state, and foreground state.
- [x] Return stable window references with lifetime validation; reject stale or
  ambiguous targets instead of choosing a similarly named replacement.
- [x] Bind browser actions to the selected dedicated browser window.

`list_windows` returns server-instance opaque IDs, native/process identity checks,
and destruction tracking. Every activation, capture, and browser input action has an
explicit `window_id`; there is no implicit per-session selection. Browser actions
remain restricted to one window in the connected dedicated profile.

Acceptance: the LLM identifies and selects the disposable Chrome window among
multiple applications and browser windows without user-prepared focus.

## 2. Activate windows and verify focus

- [x] Attempt activation through supported Windows APIs and restore a minimized
  selected window where permitted.
- [x] Confirm the exact foreground window before movement and pressure.
- [x] Return a clear activation/privilege failure without clicking another app.

`activate_window` has a two-second deadline, uses supported restore/foreground
APIs, and succeeds only after the exact target is foreground. It shares the input
worker and cancellation. Browser actions never activate a target implicitly.
`move_window_to_primary` moves a selected window to the primary monitor and re-reads
its bounds and DPI.

Acceptance: start with another application in the foreground, activate the test
browser, and confirm its identity. Also exercise denied activation and focus loss;
neither case may send a click to the wrong window.

## 3. Capture window and region screenshots

- [x] Capture the selected window or a bounded region for visual ambiguity,
  canvas, and controls without useful accessibility labels.
- [x] Include capture time, target identity, image dimensions, coordinate origin,
  monitor identity, and scale needed to map image points to desktop coordinates.
- [x] Bound image size/cost and report unavailable or stale capture conditions
  rather than treating an image as current proof of focus.

`capture_window` uses Windows Graphics Capture on Windows 10 version 1903+ to
capture covered windows without changing focus. Regions use physical pixels
relative to the captured window. Capture requires a window wholly on one monitor, rejects
minimized/changing targets, and runs separately from input. Defaults are PNG,
64 MiB source buffers, 1600-pixel longest output edge, 2 MiB encoded output, and a
two-second request deadline. Metadata defines image-to-desktop mapping. Protected
or omitted pixels cannot always be detected and are never claimed complete proof
of a control's current state. See the [exact contract](../browser.md#desktop-window-tools).

Acceptance: the LLM requests a screenshot for an ambiguous local control, locates
it, and confirms the action result. Ordinary labelled controls remain usable via
structured observations without mandatory screenshots.

## Combined acceptance

Start with another application focused. Discover the dedicated Chrome window,
activate and verify it, capture its window when needed, observe the target, click,
and confirm the fixture's expected change. Repeat over stdio and HTTP. Include
minimized/stale windows and denied focus as negative cases.

Remaining manual work: Edge, forced activation denial, protected capture, focus/overlay
behavior, hotkey activation, page zoom, mixed display scales, and cancellation after
pressure. Later retests that stop at focus or display refusal do not establish a
successful real click. See [what is not verified](../development.md#not-verified).
