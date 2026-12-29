# Architecture

[Documentation index](../README.md#documentation)

KMM is a single synchronous Rust CLI binary (`kmm`). There is no background
server or network listener, and the only state on disk is an optional local
`config.json` for screenshot retention preferences. The one long-lived process is
the helper of an opt-in elevated session. Desktop discovery,
verified focus, and Windows Graphics Capture are Windows-only; core mouse,
keyboard, screenshot retention/cleanup, and config commands compile cross-platform.

| Module | Responsibility |
| --- | --- |
| `src/main.rs`, `src/cli.rs` | Parse `clap` subcommands/flags, wire `Ctrl+C` / `Ctrl+Alt+F9` cancellation, dispatch commands, and return explicit exit codes (`0`, `1`, `2`, `130`). |
| `src/schema.rs` | JSON batch automation schema (`AutomationFile`, `AutomationBlock`, `ActionSpec`), hex window ID normalization, and full upfront validation before any OS input. |
| `src/runner.rs` | Unified executor for single commands and JSON batches: target resolution (`--monitor`, `--app`, `--abs`, default monitor `1`), screenshot-to-virtual coordinate translation (through `src/view.rs`), inter-action delays, and fail-fast step reporting. Tests live in `src/runner_tests.rs`. |
| `src/backend.rs` | `PlatformBackend` seam used by the runner (resolve monitor/window, focus, window state/ops, UI elements, screenshots) with the Windows implementation and an unsupported-platform stub. |
| `src/view.rs` | Cross-platform coordinate space: `view_size` (default screenshot size for a target) and `CoordMap` (image pixel ↔ target-relative physical pixel, and the `--map` text form). |
| `src/ui.rs` | `kmm ui` and the `ui` action: a read-only Windows UI Automation query (one cached `FindAllBuildCache` for names, types, bounds, and states) on a helper thread with its own COM and DPI setup, a 10 s deadline, and cancellation; plus the cross-platform filtering, `--find`, row cap, and conversion of element centers to click coordinates. Also reads terminal buffers for `kmm text` (UI Automation text patterns) and keeps their last lines. |
| `src/session.rs` | Windows elevated sessions: `session start` launches the hidden `session serve` helper through UAC; clients send their arguments over a local named pipe, and the helper runs each as a child `kmm` and returns its output and exit code. |
| `src/output.rs` | Token-efficient `\|`-delimited tables and compact `OK` messages, plus `--verbose` and `--json` formatters. |
| `src/cancel.rs` | Shared `CancelFlag` (`Arc<AtomicBool>`) and cancellable sliced sleeping. |
| `src/input.rs` | Synchronous `InputEngine` supporting `instant` (default: direct moves, typing without typos that still honors explicit delays) and `human` (curved moves, natural typing cadence with 5% typo/backspace correction) modes, plus clicks, double-clicks, holds, drags, wheel-step scrolling, key combos, and guaranteed defensive release on error or cancellation. |
| `src/typing.rs` | Zero-dependency SplitMix64 PRNG, QWERTY/ABNT2 keyboard adjacency map, 5% typo selection, and human typing cadence/correction delay helpers. |
| `src/motion.rs` | Bounded quintic-eased cubic Bezier trajectories and desktop coordinate validation. |
| `src/system_mouse.rs` | Windows mouse sending `MOUSEEVENTF_VIRTUALDESK` absolute moves across all monitors (including negative coordinates); other platforms use Enigo directly. |
| `src/native.rs` | Windows `ConsoleCtrlGuard` (`Ctrl+C`, `Ctrl+Break`, console close) and `HotkeyGuard` (`Ctrl+Alt+F9` emergency stop thread; it watches the key state when another `kmm` holds the hotkey). |
| `src/desktop.rs` | Windows per-monitor DPI-aware monitor enumeration (deterministic `1..N` IDs + refresh rate via `EnumDisplaySettingsW`), eligible window listing with stable lowercase hex `HWND` IDs and monitor-relative coordinates, and verified window focus. |
| `src/window_ops.rs` | Cross-platform window state model: `WindowState`/`SnapSlot`/`WindowOp`, geometric `classify` (docked slots inferred from the monitor work area), and `snap_path`, a BFS over the verified `Win`+arrow transition graph. `desktop.rs` holds the Windows API half (`apply_window_op`: minimize/maximize/restore/resize/close); `runner.rs` drives snap/unsnap by focusing, pressing one key combo, and verifying state per step. |
| `src/capture.rs` | Windows Graphics Capture (`CreateForWindow` and `CreateForMonitor`) with WIC PNG encoding directly to file, reduced to `view_size` by default, optional `--crop`, `--max-size`, and `--full` (1:1 native). |
| `src/screenshots.rs`, `src/screenshots/managed.rs` | Cross-platform screenshot retention. `screenshots.rs` holds the local config (`config.json` + env overrides, duration/size parsing) and re-exports; `managed.rs` holds the managed directory (`<temp>/kmm/screenshots`), strict `kmm-*.png` ownership guard, symlink-safe scanning, `kmm clean`, opportunistic auto-prune, and the `prepare_output` / `prune_after_capture` helpers shared by `kmm screenshot` and the `screenshot` action. Tests live in `src/screenshots_tests.rs`. |

## Key Invariants

- **Stateless safety**: window IDs are stable hex `HWND` handles rather than volatile list indices, and `resolve_window` verifies window eligibility, process lifetime, and geometry before acting.
- **Upfront batch validation**: `kmm run` validates the entire JSON payload (unknown fields, bounds, key names, text constraints) before executing step 1.
- **Fail-fast, no automatic retries**: if step `N` fails or is cancelled, execution halts immediately, releases any held mouse buttons or modifier keys defensively, and reports the exact failing step on `stderr`, after printing the output of completed steps on `stdout`. The one bounded exception is the idempotent foreground request before each `snap`/`unsnap` key (up to 5 attempts); input is never re-sent.
- **Explicit elevation**: a command reaches a session only with `--session` or `KMM_SESSION`. A session never terminates a running command; it sends `Ctrl+Break` so keys and buttons are released.
- **Screenshot coordinate parity**: `--app <id>` and `--monitor <id>` coordinates are pixels of the target's default screenshot. The runner and the capture code both derive that size from `view_size`, so no state is stored; any other capture prints a `CoordMap` to pass back with `--map`.
