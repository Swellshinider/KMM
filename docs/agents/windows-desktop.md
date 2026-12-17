# Windows Desktop Discovery, Focus, and Capture

[Specification index](specification.md)

## Monitor and Window Discovery

- Runs with per-monitor DPI awareness (`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`).
- `kmm monitors` enumerates displays via `EnumDisplayMonitors`, `GetMonitorInfoW`, `GetDpiForMonitor`, and `EnumDisplaySettingsW` (`dmDisplayFrequency` for refresh rate in Hz). Monitors are sorted deterministically with the primary display as `1`, followed by `(bounds.x, bounds.y)`.
- `kmm apps [monitor_id]` enumerates eligible visible top-level windows (`IsWindow`, `IsWindowVisible`, `GA_ROOT`, non-`WS_EX_TOOLWINDOW`, non-cloaked via `DWMWA_CLOAKED`), computes monitor-relative positions (`rel_x`, `rel_y`), and prints each window's lowercase hex `HWND` as `Id`.

## Focus Verification

- `kmm focus <app_id>` validates the handle and process identity, restores minimized windows with `ShowWindowAsync(SW_RESTORE)`, calls `SetForegroundWindow`, and polls `GetForegroundWindow()` for up to 2 seconds.
- Windows foreground-lock or elevation denials fail explicitly instead of silently claiming success.

## Screenshots

- Uses Windows Graphics Capture (`CreateForWindow` for apps, `CreateForMonitor` for monitors) and encodes PNG directly to disk via WIC.
- Window captures work even when the window is covered, refuse minimized or multi-monitor-spanning windows, refuse capture-protected windows (`GetWindowDisplayAffinity`), and re-verify geometry stability before/after readback.
- Output resolution is 1:1 native physical pixels by default so image pixel coordinates match `--app <id>` and `--monitor <id>` directly; `--crop` and `--max-size` remain opt-in.
- Omitting `-o` writes a uniquely named `kmm-*.png` file in the managed screenshot directory (`<temp>/kmm/screenshots` by default) and runs best-effort opportunistic auto-prune based on configured age, count, and total size limits without ever deleting the newly captured file or any user-owned `-o` file.
