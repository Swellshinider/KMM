# Windows Desktop Discovery, Focus, and Capture

[Specification index](specification.md)

## Monitor and Window Discovery

- Runs with per-monitor DPI awareness (`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`).
- `kmm monitors` enumerates displays via `EnumDisplayMonitors`, `GetMonitorInfoW`, `GetDpiForMonitor`, and `EnumDisplaySettingsW` (`dmDisplayFrequency` for refresh rate in Hz). Monitors are sorted deterministically with the primary display as `1`, followed by `(bounds.x, bounds.y)`.
- `kmm apps [monitor_id]` enumerates eligible visible top-level windows (`IsWindow`, `IsWindowVisible`, `GA_ROOT`, non-`WS_EX_TOOLWINDOW`, non-cloaked via `DWMWA_CLOAKED`), computes monitor-relative positions (`rel_x`, `rel_y`), and prints each window's lowercase hex `HWND` as `Id`. `--find` matches against the full title (the application name for an untitled window); printed names are limited to 300 UTF-16 units.

## Focus Verification

- `kmm focus <app_id>` validates the handle and process identity, restores minimized windows with `ShowWindowAsync(SW_RESTORE)`, calls `SetForegroundWindow` (after briefly attaching input to the current foreground thread with `AttachThreadInput`, since a plain request is denied while another process such as Snap Assist owns the foreground), and polls `GetForegroundWindow()` for up to 2 seconds.
- Windows foreground-lock or elevation denials fail explicitly instead of silently claiming success.

## Window State and Snapping

- `State` is derived per window: `IsIconic` → `minimized`, `IsZoomed` → `maximized`, otherwise the visible frame (`DWMWA_EXTENDED_FRAME_BOUNDS`) is matched, within 6 px, against the left/right halves and four quarters of the monitor work area (`rcWork`). Windows exposes no snapped flag, so this is a geometric inference.
- `minimize`, `maximize`, and `restore` call `ShowWindowAsync` and poll until the state changes (2 s timeout, no retry). `resize` calls `SetWindowPos` (no move/activate/z-order) with the invisible DWM border compensated, so the visible frame matches the requested size, then verifies it.
- `close` posts one `WM_CLOSE` with `PostMessageW` (never `SendMessage`, which would block on a modal dialog). A disabled window (`IsWindowEnabled`) is refused first, so a second `close` cannot stack dialogs. UIPI denies the post to an elevated window from a non-elevated process (`ERROR_ACCESS_DENIED`). Success means, within 2 s, that the handle is destroyed, reused by another process or thread, or invisible and not hung (`IsHungAppWindow`). Cloaking is not treated as closing.
- `snap`/`unsnap` use real `Win`+arrow shortcuts. Verified transitions (Windows 11 build 26200, one monitor): normal ←→ left/right via `Win+←`/`Win+→` (the opposite arrow restores the pre-snap rectangle); left/right ↑/↓ → top/bottom quarter; a quarter's opposite vertical arrow returns to the half; maximized `Win+↓` → normal. Edges that minimize or wrap to another monitor are deliberately not used. KMM focuses the target before each key and checks the resulting state; any mismatch fails without retrying.
- After docking, Windows opens Snap Assist (an `explorer.exe` window) a few hundred ms later and it takes the foreground. Between steps KMM automatically waits 400 ms for it to appear, then focuses the target again; the final refocus is best effort. Foreground requests briefly attach to the current foreground thread (`AttachThreadInput`, no input sent) because a plain request is denied while another process owns the foreground; Windows may still deny it and `focus` then fails explicitly.
- Slow machines: before each key, a *denied* foreground request is retried up to 5 attempts (400 ms apart), and after each successful focus KMM waits 150 ms and confirms the target still owns the foreground (Snap Assist can take it back right after a focus, which would send the key to the flyout), and the resulting state is polled for up to 5 s. Only these idempotent operations are retried: the `Win`+arrow key is **never** re-sent, because it is state dependent and a second press would dock to the wrong slot. Other failures (closed window, wrong resulting state) fail immediately. Keys sent to elevated targets are blocked by UIPI unless they are sent from an elevated session.

## Terminal Text

- `kmm text` accepts the window classes `CASCADIA_HOSTING_WINDOW_CLASS` (Windows Terminal) and `ConsoleWindowClass`, and reads UI Automation `TextPattern` ranges. In Windows Terminal only `TermControl` elements are read, because tab titles expose text too. Each split pane is one element; hidden tabs are not in the tree. Observed on Windows 11 build 26200 with Windows Terminal 1.25; a full 9000-line scrollback reads in milliseconds.
- A non-elevated process sees an elevated terminal's window but none of its text.

## Elevated Sessions

- `session start` runs `kmm session serve <tag> <client pid> <user SID>` with `ShellExecuteExW` (`runas`, minimized). The pipe `\\.\pipe\kmm-<tag>` has one instance, rejects remote clients, grants only that SID, and carries a medium integrity label (no read or write up) so the non-elevated caller can open it.
- `start` checks that the pipe server is the process it launched; the helper checks that the first client is `start`, then hands it a secret from the system's random generator. Every request carries the secret; only the tag is visible in the pipe name. The id also holds the helper's pid, and a client sends nothing to a pipe served by another process.
- A silent client is dropped after 5 seconds, a wrong secret is answered without the request lock, and replies are not flushed, so a caller without the secret cannot hold off the emergency stop or the idle limit.
- The helper keeps its executable open with read sharing only, and runs that path. `build.rs` sets `/DEPENDENTLOADFLAG:0x800` so imports resolve from System32.
- The helper runs each request as a child `kmm` in its own process group on the helper's console, and interrupts it with `Ctrl+Break` when the client disconnects or the session ends. It owns `Ctrl+Alt+F9`; children do not register it, and cancel by themselves if the helper dies.
- Closing the session window releases held input and ends the process within about 4 seconds.

## Screenshots

- Uses Windows Graphics Capture (`CreateForWindow` for apps, `CreateForMonitor` for monitors) and encodes PNG directly to disk via WIC.
- Window captures work even when the window is covered, refuse minimized or multi-monitor-spanning windows, refuse capture-protected windows (`GetWindowDisplayAffinity`), and re-verify geometry stability before/after readback.
- Output is reduced by default (long edge at most 1280 px and 1568 visual tokens), and `--app <id>` / `--monitor <id>` coordinates are pixels of that image. `--crop`, `--max-size`, and `--full` (1:1 physical pixels) are opt-in and print the target and `--map` to pass with coordinates read from them.
- Omitting `-o` writes a uniquely named `kmm-*.png` file in the managed screenshot directory (`<temp>/kmm/screenshots` by default) and runs best-effort opportunistic auto-prune based on configured age, count, and total size limits without ever deleting the newly captured file or any user-owned `-o` file.
