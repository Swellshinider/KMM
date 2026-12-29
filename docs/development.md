# Development and Validation

[Documentation index](../README.md#documentation) · [Contributing](contributing.md)

## Validation Commands

CI runs formatting, Clippy, tests, and a release build on Windows and Linux. It
uses GitHub-hosted runners only, because a pull request from a fork executes its
code on the runner. macOS is not built or tested in CI:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
cargo build --release --locked
```

## Release Build

`.cargo/config.toml` links the C runtime statically, so `kmm.exe` does not need the
Visual C++ redistributable. A published binary must also not embed local paths.
`RUSTFLAGS` replaces the config file's flags, so it repeats `crt-static`:

```powershell
$env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$env:USERPROFILE=~"; cargo build --release --locked
```

Attach the third-party notices to the release with the binary. They come from
[`cargo-about`](https://github.com/EmbarkStudios/cargo-about) (`cargo install
cargo-about --locked --features cli`), configured by `about.toml` and `about.hbs`:

```powershell
cargo about generate --locked --fail about.hbs -o target/release/THIRD-PARTY-LICENSES.txt
```

## Testing as a CLI User / Agent

Default automated tests use `FakeMouse` and `FakeBackend` and require no desktop.
Binary integration tests in `tests/cli.rs` exercise the compiled `kmm` executable
(`--help`, invalid argument exit codes, `wait`, `config`, `clean`, and
invalid JSON validation via file and stdin `-`).

When changing Windows desktop discovery, focus, screenshots, or input behavior,
validate the release binary `target/release/kmm.exe` against a disposable test
window (for example, a scratch PowerShell WinForms window that logs mouse/keyboard
events — never a personal application):

1. `kmm monitors` and `kmm monitors --verbose` (verify resolutions, refresh rates, origins).
2. `kmm apps 1` (verify stable hex HWND IDs and monitor-relative positions) and
   `kmm apps --find <text>` (verify that only windows with that text in the title are listed).
3. `kmm focus <id>` (verify restoration and foreground activation of the disposable window).
4. `kmm screenshot <id> -o target/tmp/win.png` and `kmm screenshot --monitor 1 -o target/tmp/mon.png`
   (verify valid PNGs, long edge at most 1280 px, readable small text). Click a control at
   the pixels read from the image and verify that the window logs the expected physical point
   (within 2 px). Repeat with `--crop` plus the printed target and `--map`, and on a second
   monitor if there is one.
5. `kmm ui <id>` and `kmm ui <id> --find <text>` (verify that clicking each `At` triggers the right
   control, on a window wider than 1280 px and on a scaled monitor too, and that password contents
   never appear). Run it only on the disposable window: it reads the text of the application.
6. `kmm window <id> restore|maximize|minimize|resize 800x600|snap <slot>|unsnap` and `kmm apps` (verify `State` after each step, and that `unsnap` restores the pre-snap size).
   `kmm window <id> close`, on disposable windows only: one without a dialog (`OK`, gone from
   `kmm apps`), one that shows a save dialog on close (`ERR:` after 2 s, one close event, window
   and process still there), a second `close` while the dialog is open (refused, no new event),
   and one that hides itself instead of closing (`OK`).
7. `kmm run -` via stdin exercising `focus`, `move-click`, `type`, `key`, `scroll-down`,
   `hold`, and a final `screenshot` on the disposable window (verify the screenshot line before
   `OK n/n actions`, and that a failing later step still prints it before `ERR:`).

8. `kmm text <id>` on disposable Windows Terminal (two panes, two tabs) and classic console windows; a non-terminal window must be refused.
9. `kmm session start --no-elevate` (no UAC prompt): run a batch, then check that no button stays held after killing the client, pressing `Ctrl+Alt+F9` (idle, busy, and during a non-session command), and closing the session window. Elevated: `kmm session start` against an administrator terminal you opened for the test, with read-only commands.

Select the session window by its exact title (`kmm session`) and owning process before
closing it from a script; a loose title match can hit a personal window.

The capture backend pins `GraphicsCapture.dll` for the `kmm` process lifetime so
late WinRT runtime callbacks cannot execute unloaded code. See the comment in
[src/capture.rs](../src/capture.rs).

## Evidence Classes

Report validation evidence separately in three classes:

- **Automated (simulated)**: unit and CLI tests without desktop input.
- **Scripted desktop**: automated scripts invoking `kmm.exe` against a disposable window on Windows.
- **Manual**: interactive checks such as pressing physical `Ctrl+Alt+F9` during a long `hold` or `run`.

### Not Yet Verified on Real Hardware

- Forced activation denial, protected capture (`WDA_EXCLUDEFROMCAPTURE`), and physical `Ctrl+Alt+F9` trigger under load.
- Window snapping on multiple monitors, other Windows builds, and elevated windows; physical `Ctrl+C`/`Ctrl+Alt+F9` during `snap`.
- Elevated sessions: verified on Windows 11 build 26200 (UAC approval, `focus`, `type`, `key`, `text` against an administrator Windows Terminal, `stop`). While it was open, renaming `kmm.exe` and a wrong secret were refused. Not verified: a declined prompt, approval with a separate administrator account, and the `Ctrl+Alt+F9` key-state fallback of a non-session command while an elevated window has the foreground.
- `window close` on real windows, including save dialogs and elevated windows.
- Three or more monitors, mixed DPI scales beyond the primary/secondary test layouts, and macOS/Linux real-desktop input.
