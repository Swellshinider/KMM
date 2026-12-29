<h1 align="center">Kernel Mouse Move (kmm)</h1>

A standalone CLI that lets AI agents and users see and control the desktop:
list monitors and windows, read controls and terminal output as text, take
reduced screenshots, click, drag, scroll, type, manage windows, and run JSON
batches. No server or daemon (only an optional, temporary administrator session),
and compact output to save tokens.

Windows 10 1903+ is the supported platform. macOS and Linux/X11 are experimental,
with basic mouse and keyboard actions only; Wayland is excluded.

Smooth movement (`--mode human`) is not a guarantee of human origin or
undetectable input.

## Install

On Windows x64, download `kmm.exe` from
[Releases](https://github.com/Swellshinider/KMM/releases) and put it on your
`PATH`. The binary is unsigned, so SmartScreen may warn about it.

Or build from source with the [prerequisites](docs/setup.md):

```sh
cargo install --path . --locked
```

## Use

```sh
kmm apps                              # list windows and their ids
kmm apps --find notepad               # only windows with this in the title
kmm ui 1a04f2 --find save             # button|Save|612,344
kmm focus 1a04f2
kmm click 612,344 --app 1a04f2
kmm type "Hello, World!"
kmm key ctrl+s
kmm screenshot 1a04f2 -o window.png
kmm window 1a04f2 close               # like clicking its X; never forced
kmm run automation.json               # several steps in one call
kmm text 70a40                        # last lines of a terminal
kmm session start                     # one UAC prompt, for administrator windows
kmm --session <id> focus 70a40        # any command, elevated
```

`Ctrl+C`, or `Ctrl+Alt+F9` on Windows, stops any input immediately.

See [CLI usage and JSON schema](docs/usage.md) for every command, or run
`kmm --help`.

## Agent skill

Copy the [skills/kmm](skills/kmm/SKILL.md) folder into your agent's skills
directory.

## Documentation

- [CLI usage, coordinates, actions, and JSON schema](docs/usage.md)
- [Setup, build, and security model](docs/setup.md)
- [Architecture](docs/architecture.md)
- [Development and validation](docs/development.md)
- [Contributing](docs/contributing.md)
- [Specification and design notes](docs/agents/specification.md)

## License

[Apache License 2.0](LICENSE)
