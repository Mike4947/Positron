# Results

Every number here was measured. Nothing is estimated.

## Compressing a minimised app

**Compressing one minimised VS Code gave back about 500 MiB of RAM** two minutes later, from an app that was using about
850 MiB. That is the lower of two ways to count it, against a minimised VS Code that was left alone. In
[everyday use](#the-tray-app-doing-it-by-itself) it can be less, down to nothing, when Windows has already shrunk the app.

| Two minutes after | Median of 6 pairs | Lowest | Highest |
|---|---|---|---|
| RAM in use on the whole PC, compared with the pair's other half | **577 MiB less** | 220 | 711 |
| This app's RAM, minus the compressed copy and pages still waiting | **499 MiB less** | 252 | 574 |
| The app's own private RAM, as Task Manager shows it | 855 → 65 MiB | | |

The last row is not RAM saved. Windows keeps the compressed copy, about a third of the size. Commit did not change.

| | |
|---|---|
| PC | Windows 11 Home build 26300, 16 logical processors, 15.7 GiB RAM, 83 to 90% in use |
| App | VS Code 1.150.0 with a new profile and a TypeScript project of 120 files, 12 processes |
| Method | A fresh start each time, one minute open, five minutes minimised, then compressed or left alone, in random order |
| Data | [Every reading](compress-test.csv) |

What it costs, from the same tests:

| | Left alone | Compressed |
|---|---|---|
| Processor time of the whole PC in the first 10 s | – | about 7 s more |
| Time to draw the window again, best case (6 of each) | 44 ms | 51 ms |
| The same when Windows had reused the old pages (3 of each) | 50 ms | 135 ms |
| Memory that came back by itself while minimised, after 2 min | – | 8% |

All 12 processes kept running, the app answered straight away, and it closed normally each time.

### The tray app doing it by itself

Three single runs on the same PC with other programs open. Nobody touched the app or Positron in between.

| App | Before it was minimised | Just before compressing | About 2 min after | Growth of Windows' compressed memory | Given back |
|---|---|---|---|---|---|
| Cursor 3.21.18 | 1,144 MiB | 1,076 MiB | 212 MiB | 365 MiB | **about 500 MiB** |
| VS Code 1.150.0 | 1,036 MiB | 450 MiB | 138 MiB | 50 MiB | **about 260 MiB** |
| VS Code 1.150.0, with a 10-minute wait | 1,039 MiB | 184 MiB | 149 MiB | 68 MiB | **nothing** |

RAM was so short that Windows had already shrunk VS Code by itself, so there was less left to do. That is why Positron
now waits 5 minutes and not 10. After it compressed Cursor, RAM use on the PC went from 94% to 87%, but other programs
changed too, so not all of that is Positron's doing. Each app answered within 17 ms after it was opened again, and all
closed normally. [Every reading](live-runs.csv)

What this does not show:

- Other apps, or how much battery it uses. Positron does not do it by itself on battery.
- A PC with plenty of free RAM. Positron does not do it by itself below your target.
- What Windows would have done later. When RAM gets tight it trims apps by itself, so part of the gain is doing it early.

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
| Private working set, 10 minutes idle in watch mode | under 10 MiB | **1.41 MiB** at most, 1.36 MiB on average |
| CPU, same test | under 0.1% | **0.0004%** of all processors |
| The three live runs above, in which it also scanned, notified and compressed an app | the same | 2.05 MiB at most, 0.007% CPU |
| CPU at start, first menu, each scan in the tray, in 0.1.0 | – | about 50, 140 and 70 ms |
| One full scan | – | 105–133 ms for about 340 processes |
| Same source built in two folders | – | identical files |

Run the first two yourself with `scripts\idle-test.ps1`.

## Checks

[GitHub runs these](https://github.com/Mike4947/Positron/actions/workflows/windows.yml) on Windows Server 2025 for
every change:

- formatting, Clippy and 108 tests, 10 of them with real windows and processes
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
