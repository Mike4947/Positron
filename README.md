# Positron

Electron apps each bring their own copy of Chromium. Positron does the opposite: it shows what is using
your RAM and helps you run the web version of a desktop app in the Chrome or Edge you already have open.

It is a small Windows 11 (x64) program written in Rust. It has no dashboard, service, administrator
prompt, analytics or network code. It does not limit RAM use, and it closes an app only after you agree.

## Install

Run `PositronSetup.exe`. It installs for your account only, in `%LOCALAPPDATA%\Programs\Positron RAM`.
Remove it in Windows Settings, under Installed apps.

- The installer is **not signed**, so Windows SmartScreen may warn about it.
- Posit also makes a data-science editor called Positron. This project uses its own folder, registry and
  settings names (`Positron RAM`, `PositronRAM`), so it is built not to touch that app.
- Unattended: `PositronSetup.exe --silent [--login] [--add-to-path] [--allow-downgrade]`, and
  `positron-tray.exe --uninstall --silent [--keep-data]`.

## Use

| To do this | Command | Tray menu |
|---|---|---|
| See RAM use and the largest apps | `positron scan [--top N] [--json]` | Scan |
| Open a web version | `positron open slack` | Web apps |
| Add an "Open in browser" Start menu shortcut | `positron shortcut add slack` | Web apps |
| Move from the desktop app to the web version | `positron switch slack` | Web apps |
| Add your own app | `positron map add <name> <https address> [program.exe]` | Web apps, Add an app |
| Measure desktop against web | `positron compare slack [--csv file]` | Web apps |
| Change the target or browser | `positron settings target 75`, `positron settings browser edge` | Settings |

Every command does one job and exits. Slack (`https://slack.com/signin`) and VS Code for the Web
(`https://vscode.dev/`, which has no terminal or debugger and only some extensions) are built in.

- **Shortcuts** start your browser directly with your normal profile. They need no Positron process and
  leave your existing shortcuts and defaults alone.
- **Switching** opens the web version first and asks whether it works for you. It then lists the windows
  it would close, asks again, checks that they still belong to the same processes and sends a normal
  close request. Save prompts are respected. If the app stays in the notification area, Positron says so.
  It never ends or suspends a process.
- **Watch mode** is the tray app. Every 10 seconds it reads system memory and nothing else. After 30
  seconds above the target (75%) it scans once and shows one notification. The next one needs a drop
  below 70% and at least 10 minutes. Starting at login is off unless you turn it on.

## What was checked in Electron

Read at commit [`54b8578`](https://github.com/electron/electron/tree/54b8578b4db6f629df14f2ee884235863ef710c8)
(main, 21 December 2026).

| Finding | Source |
|---|---|
| An app's own `.exe` starts Chromium inside itself by calling `content::ContentMain` | [electron_main_win.cc L221–236](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/shell/app/electron_main_win.cc#L221-L236) |
| Chromium's browser, GPU and renderer code and Node.js are linked into it | [BUILD.gn L692–696](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/BUILD.gn#L692-L696), [L723](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/BUILD.gn#L723), [L764](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/BUILD.gn#L764) |
| Each release pins one Chromium version and one Node.js version | [DEPS L4–7](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/DEPS#L4-L7) |
| Bundling is deliberate, for stability, security and performance | [why-electron.md L60–78](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/docs/why-electron.md#L60-L78) |
| Every app has its own main process and a renderer for each window | [process-model.md L44](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/docs/tutorial/process-model.md#L44), [L114](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/docs/tutorial/process-model.md#L114) |
| The same `.exe` can also run as plain Node.js or as the crash handler | [electron_main_win.cc L153–208](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/shell/app/electron_main_win.cc#L153-L208) |
| Apps may rename `electron.exe` and change its details | [application-distribution.md L83–84](https://github.com/electron/electron/blob/54b8578b4db6f629df14f2ee884235863ef710c8/docs/tutorial/application-distribution.md#L83-L84) |

So there is **no supported switch that makes an Electron program use Chrome, Edge or WebView2**. The engine
is part of the program. Positron does not patch apps, inject code, replace DLLs or repack ASAR files. Using
the web version is the only route it offers.

### Where the original plan was changed

- **Finding Electron apps.** File names, version details and Chromium helper processes are weak evidence.
  Released builds keep the name `electron.exe` in the program's export table even after a rebrand, and
  export Node.js functions. Positron reads that, gives a confidence and lists its reasons. Browsers,
  WebView2, CEF apps and plain `node.exe` are not counted. The name was seen in the apps on the test PC.
  Electron does not document it, so it may change.
- **Private working set is not the whole cost.** Windows compresses memory when RAM is short, and that part
  disappears from the app's figure. Scans therefore rank by private working set but show commit next to it
  and explain the difference. The two are never added together.
- **Some processes cannot be opened without administrator rights.** For those only, Positron uses a field of
  `NtQuerySystemInformation` that Microsoft does not document. It first checks that field against the
  documented counter and marks the figures with `~`. If the check fails, they are shown as missing.
- **75% is a time to tell you, not a limit.** No program can safely promise a maximum. Positron does not trim
  working sets, flush caches or change the page file, because that moves the cost elsewhere.
- **Moving to the web does not free everything the desktop app used.** Part of it moves into the browser. Only
  `positron compare` shows the net effect: three pairs in alternating order, 30 s to settle and 60 s of
  samples each, measured across the whole PC. It answers "inconclusive" when the trials disagree or vary
  too much.

## Results

Measured on 29 December 2026 on one PC: Windows 11 Home build 26300, 16 logical processors, 15.7 GiB RAM,
in normal use.

| Check | Target | Result |
|---|---|---|
| Private working set, 10 minutes idle in watch mode | under 10 MiB | **1.27 MiB** at most, 0.31 MiB on average |
| CPU, same test | under 0.1% | **0.0003%** of all processors |
| Another 10 minutes with a 60% target, so it scanned and sent a notification; the menu was also opened | the same | 3.32 MiB at most, 0.009% CPU |
| CPU at start, first menu, each scan in the tray | – | about 50, 140 and 70 ms |
| One full scan | – | 105–133 ms for about 340 processes |
| Installer size | – | 1,654,272 bytes (programs: 637,952 and 611,840) |
| Same source built in two folders | – | identical files |
| Install, upgrade, refused downgrade, removal | – | 27 of 27 checks passed without administrator rights |
| Format, Clippy, tests, Rust 1.85 build | – | passed; 84 tests, 7 of them with real windows and processes |

The tests cover renamed apps, false positives, grouping, missing counters, threshold timing, unsafe addresses,
declined closing, save prompts and apps that stay in the notification area. The menus and dialogs were
also run and looked at, including a full switch with a stand-in app and a stand-in browser. Windows
confirmed showing a notification sent with the same call as Positron's, and a click on it was received.

**Not measured or not tested:**

- **RAM saved by moving a real app to the web.** Slack was not installed on the test PC. `compare` was only run
  with short timings and a stand-in app, and correctly answered "inconclusive". No saving is claimed.
- Signing in to a web version, and opening one in the real Chrome or Edge.
- Real sleep and resume, an Explorer restart, and apps running as administrator. The code handles them, and
  the timing part of sleep has unit tests.
- Other PCs and Windows versions, and a PC without developer tools.
- The GitHub workflow in `.github/workflows/windows.yml`. It has not run yet.

## Build

Needs Windows, Rust 1.85 or newer and the Visual C++ build tools. The only dependency is `windows-sys`.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1
```

This writes `dist\PositronSetup.exe` and prints sizes and hashes. Other checks:

```powershell
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
powershell -ExecutionPolicy Bypass -File scripts\verify-install.ps1
powershell -ExecutionPolicy Bypass -File scripts\idle-test.ps1
```

`verify-install.ps1` really installs, upgrades and removes Positron for your account. It refuses to start if
Positron is already installed.
