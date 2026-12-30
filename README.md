<div align="center">

<img src="assets/icon.png" width="112" alt="Positron logo">

# Positron

**The opposite of an Electron.**<br>
See which apps eat your RAM, shrink the ones you are not looking at, and move the rest into the browser you already
have open.

[![Release](https://img.shields.io/github/v/release/Mike4947/Positron?style=flat-square&label=release&color=1f5fd0)](https://github.com/Mike4947/Positron/releases/latest)
[![Checks](https://img.shields.io/github/actions/workflow/status/Mike4947/Positron/windows.yml?branch=main&style=flat-square&label=checks)](https://github.com/Mike4947/Positron/actions/workflows/windows.yml)
[![License](https://img.shields.io/github/license/Mike4947/Positron?style=flat-square&color=1f5fd0)](LICENSE)
![Windows 11](https://img.shields.io/badge/Windows%2011-x64-0078d4?style=flat-square)
[![Rust](https://img.shields.io/badge/Rust-1.85%2B-b7410e?style=flat-square&logo=rust)](Cargo.toml)
![Installer size](https://img.shields.io/badge/installer-1.6%20MB-2ea44f?style=flat-square)

[**Download**](https://github.com/Mike4947/Positron/releases/latest/download/PositronSetup.exe) ·
[How it works](docs/how-it-works.md) ·
[Results](docs/results.md)

<img src="docs/images/hero.png" width="860" alt="Positron's tray menu listing the largest apps, and its question before it closes Visual Studio Code">

</div>

## Why

Every Electron app brings its own copy of Chromium. Open three and you run three extra browsers. Many of
them also have a web version that runs in the browser you already use.

## What it does

- **Finds Electron apps**, even renamed ones, and shows their real share of your RAM.
- **Compresses the ones you are not looking at.** When RAM is short, an Electron app you left minimised for 5 minutes
  gets its memory compressed. It keeps running and opens as usual.
- **Moves you to the web version.** It opens the page first and closes the desktop app only when you say so.
- **Watches quietly.** One notification when RAM stays above your target. No nagging.
- **Measures the difference** on your own PC, and says "inconclusive" when it can't tell.
- **Stays tiny.** Under 1.5 MiB of private RAM while idle, in a 1.6 MB installer.

No admin rights, no service, no analytics, no network code. It never force-closes or suspends an app.
[What it does to keep you safe](docs/how-it-works.md#safety)

## Install

1. Download [**PositronSetup.exe**](https://github.com/Mike4947/Positron/releases/latest/download/PositronSetup.exe) and run it.
2. Choose **Start Positron**, then click the blue plus near the clock. Windows may hide it behind the `^` arrow.

> [!NOTE]
> The installer is not signed yet, so Windows may show a SmartScreen warning. You can compare its SHA-256 with
> the one on the [release page](https://github.com/Mike4947/Positron/releases/latest) or [build it yourself](#build).

## Command line

| Command | What it does |
|---|---|
| `positron scan` | Show RAM use and the largest apps |
| `positron compress` | Compress minimised Electron apps now |
| `positron switch vscode` | Move from the desktop app to the web version |
| `positron open slack` | Open a web version |
| `positron shortcut add slack` | Add an "Open in browser" Start menu shortcut |
| `positron map add <name> <https address> [program.exe]` | Add your own app |
| `positron compare vscode` | Measure desktop against web |
| `positron settings target 75` | Change when it notifies you and starts compressing |
| `positron settings compress off` | Stop compressing apps by itself |
| `positron settings compress never slack.exe` | Leave one app alone |

Slack and VS Code are built in. The tray menu does the same things.

## Does it save RAM?

It can. There are two ways, and both were measured across the whole PC, not taken from one app's own figure.

| | RAM given back | Measured on |
|---|---|---|
| **Compress** a minimised VS Code that used about 850 MiB | about **500 MiB** | One PC at 83 to 90% RAM use, 6 pairs |
| **Switch** VS Code to its web version in Chrome | **419 MiB**, 95% interval 395 to 471 | A clean Windows machine, 10 pairs |

When RAM is very short, Windows shrinks minimised apps by itself, and then there is less left to give back. With the
tray app doing it by itself, Cursor gave back about 500 MiB, VS Code 260 MiB, and VS Code after a longer wait nothing.

Your apps, projects and extensions will change these numbers. Run `positron compress` or `positron compare vscode` to
get yours. [Method and raw data](docs/results.md)

## Good to know

- A compressed app takes a moment longer to draw when you open it: at worst 135 ms instead of 50 ms in our tests.
- Task Manager will show the app fall much further than the RAM you get back. Windows keeps a compressed copy.
- The web version can do less. VS Code for the Web, for example, has no terminal or debugger.
- Positron can't make an Electron app use your browser's engine. [No supported switch does that](docs/how-it-works.md#what-electron-does).
- Not related to Electron, or to [Posit's Positron](https://github.com/posit-dev/positron), the data-science editor.

## Build

You need Windows, Rust 1.85 or newer and the Visual C++ build tools.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1
```

Bug reports and new web apps are welcome in [Issues](https://github.com/Mike4947/Positron/issues).

## License

[GPL-3.0](LICENSE)
