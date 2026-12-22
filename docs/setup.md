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

- KMM runs strictly as a local, short-lived CLI process — it opens **no** network sockets, HTTP ports, or background daemons.
- Windows UIPI / elevation privilege boundaries are preserved: a non-elevated `kmm` process cannot inject input into or force-focus elevated (Administrator) windows.
- `Ctrl+Alt+F9` (Windows) and `Ctrl+C` stop active input immediately and release any held mouse buttons or keyboard modifiers.
