# Results

Every number here was measured. Nothing is estimated.

## Web against desktop

**VS Code in Chrome used 419 MiB less RAM than desktop VS Code**, across the whole PC. That is the median of 10 pairs,
with a 95% interval of 395 to 471 MiB. The smallest difference was 377 MiB and the largest 507 MiB.

| | |
|---|---|
| PC | GitHub's Windows Server 2025 runner, 16 GB RAM |
| Versions | VS Code 1.151.1, Chrome 159.0.8154.59 |
| Open in both | One new window with the Welcome page. Chrome also had one empty window all the time |
| Method | `positron compare vscode --trials 10`: alternating order, 30 s to settle, 60 s of samples |
| Data | [Every reading](vscode-benchmark.csv), [script](../scripts/benchmark.py), [run](https://github.com/Mike4947/Positron/actions/runs/52637338233) |

What this does not show:

- Real projects, extensions and other apps. Expect a different number, larger or smaller.
- Equal features. VS Code for the Web has no terminal or debugger and only some extensions.
- Other PCs. This is one machine on one day.

Two earlier runs are not used. The first had three pairs and was inconclusive, and its desktop version also showed a
sign-in screen. The second had a script error that left an extra window open in alternate trials.

## Positron itself

Measured on 29 December 2026 on one PC: Windows 11 Home build 26300, 16 logical processors, 15.7 GiB RAM,
in normal use.

| Check | Target | Result |
|---|---|---|
| Private working set, 10 minutes idle in watch mode | under 10 MiB | **1.27 MiB** at most, 0.31 MiB on average |
| CPU, same test | under 0.1% | **0.0003%** of all processors |
| Another 10 minutes with a 60% target, so it scanned and sent a notification; the menu was also opened | the same | 3.32 MiB at most, 0.009% CPU |
| CPU at start, first menu, each scan in the tray | – | about 50, 140 and 70 ms |
| One full scan | – | 105–133 ms for about 340 processes |
| Same source built in two folders | – | identical files |

Run the first two yourself with `scripts\idle-test.ps1`.

## Checks

[GitHub runs these](https://github.com/Mike4947/Positron/actions/workflows/windows.yml) on Windows Server 2025 for
every change:

- formatting, Clippy and 86 tests, 7 of them with real windows and processes
- a build with Rust 1.85, the oldest supported version
- building the installer, then a real install, upgrade, refused downgrade and removal

Also seen working on a clean Windows Server 2025 machine: finding the real VS Code, draw.io and MarkText as
Electron apps, and closing the real VS Code through the full switch. The screenshots come from that run.

## Not tested

- Signing in to a web version.
- Real sleep and resume, an Explorer restart, and apps running as administrator. The code handles them, and
  the timing part of sleep has unit tests.
- Slack's desktop app.
- A range of PCs. If something is off on yours, please [open an issue](https://github.com/Mike4947/Positron/issues).
