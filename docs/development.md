# Development and Validation

[Documentation index](../README.md#documentation) · [Contributing](contributing.md)

## Validation Commands

CI runs formatting, Clippy, tests, and a release build on GitHub-hosted Windows and
Linux runners. Do not attach self-hosted runners to this public repository: a pull
request from a fork could run code on them. macOS is not built or tested in CI:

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
2. `kmm apps 1` (verify stable hex HWND IDs and monitor-relative positions).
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
7. `kmm run -` via stdin exercising `focus`, `move-click`, `type`, `key`, `scroll-down`,
   `hold`, and a final `screenshot` on the disposable window (verify the screenshot line before
   `OK n/n actions`, and that a failing later step still prints it before `ERR:`).

The capture backend pins `GraphicsCapture.dll` for the `kmm` process lifetime so
late WinRT runtime callbacks cannot execute unloaded code. See the comment in
[src/capture.rs](../src/capture.rs).

## Evidence Classes

Report validation evidence separately in three classes:

- **Automated (simulated)**: unit and CLI tests without desktop input.
- **Scripted desktop**: automated scripts invoking `kmm.exe` against a disposable window on Windows.
- **Manual**: interactive checks such as pressing physical `Ctrl+Alt+F9` during a long `hold` or `run`.

### Not Yet Verified on Real Hardware

- Forced activation denial, protected capture (`WDA_EXCLUDEFROMCAPTURE`), and physical `Ctrl+Alt+F9` trigger under load (checked by hand only during a `hold`).
- Window snapping on multiple monitors, other Windows builds, and elevated windows. `Ctrl+C`/`Ctrl+Alt+F9` during `snap` is verified only by scripted desktop trial (injected events, one monitor).
- Three or more monitors, mixed DPI scales beyond the primary/secondary test layouts, and macOS/Linux real-desktop input.
