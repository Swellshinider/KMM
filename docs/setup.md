# Setup

[Documentation index](../README.md#documentation)

## Prerequisites

- **Rust stable** (`rustup`, Cargo, Rust 2024 edition).
- **Windows 10 version 1903+** (primary supported platform):
  - MSVC toolchain and Microsoft C++ Build Tools.
  - Supported graphics hardware for Windows Graphics Capture (`kmm screenshot`).
- **Linux/X11** (experimental, basic input only): `libxkbcommon-dev` (`sudo apt-get install libxkbcommon-dev`). Wayland is excluded.
- **macOS** (experimental, basic input only): Accessibility permission granted to your terminal for Enigo input.

## Build and Install

From the repository root:

```sh
cargo build --release --locked
```

The compiled executable is `target/release/kmm.exe` on Windows (`target/release/kmm` on macOS/Linux).

To install `kmm` onto your `PATH`:

```sh
cargo install --path . --locked
```

Verify the installation:

```sh
kmm --help
kmm --version
```

## Security Model

- KMM runs as a local, short-lived CLI process — it opens **no** network sockets or HTTP ports and installs no daemon.
- Windows UIPI / elevation privilege boundaries are preserved: a non-elevated `kmm` process cannot inject input into, read, or force-focus elevated (Administrator) windows.
- The one exception is an [elevated session](usage.md#elevated-sessions-administrator-windows), which you approve through UAC. Its helper accepts commands on a local named pipe that only your user can open, rejects remote clients, and requires a random secret that is never written to disk or put on the helper's command line. It is still not a security boundary: a program running as you that obtains the session id can act as administrator until the session ends.
- The helper keeps `kmm.exe` locked against replacement, and Windows release builds load imported DLLs from System32 only. A program running as you can still change a `kmm.exe` in a folder you can write to **before** you approve a session, and redirect files an elevated session writes (screenshots, configuration). For a stronger setup, install `kmm.exe` in a folder only administrators can change.
- If your account is not an administrator and you approve with another account, the session's commands run as that account, with its temporary folder and configuration; you may be unable to open the screenshots they save.
- `Ctrl+Alt+F9` (Windows) and `Ctrl+C` stop active input immediately and release any held mouse buttons or keyboard modifiers.
