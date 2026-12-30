# How Positron works

<img src="images/web-apps.png" width="520" alt="The Web apps menu"> <img src="images/close.png" width="340" alt="The question before closing an app">

- **Shortcuts** start your browser directly with your normal profile. They need no Positron process and
  leave your existing shortcuts and defaults alone.
- **Switching** opens the web version first and asks whether it works for you. It then lists the windows
  it would close, asks again, checks that they still belong to the same processes and sends a normal
  close request. Save prompts are respected. If the app stays in the notification area, Positron says so.
  It never ends or suspends a process.
- **Watch mode** is the tray app. Every 10 seconds it reads system memory and nothing else. After 30
  seconds above the target (75%) it scans once and shows one notification. The next one needs a drop
  below 70% and at least 10 minutes. Starting at login is off unless you turn it on.

## What Electron does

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

## Design choices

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
  too much. With six pairs or more (`--trials 10`) it also gives a 95% interval for the median, and
  reports a difference only when that whole interval is more than 50 MiB from zero.
