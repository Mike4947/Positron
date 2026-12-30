# How Positron works

<img src="images/web-apps.png" width="520" alt="The Web apps menu"> <img src="images/close.png" width="340" alt="The question before closing an app">

- **Shortcuts** start your browser directly with your normal profile. They need no Positron process and
  leave your existing shortcuts and defaults alone.
- **Switching** opens the web version first and asks whether it works for you. It then lists the windows
  it would close, asks again, checks that they still belong to the same processes and sends a normal
  close request. Save prompts are respected. If the app stays in the notification area, Positron says so.
  It never ends or suspends a process.
- **Watch mode** is the tray app. Every 10 seconds it reads system memory and which windows are out of
  sight, and nothing else. After 30 seconds above the target (75%) it scans once and shows one
  notification. The next one needs a drop below 70% and at least 10 minutes. Starting at login is off
  unless you turn it on.
- **Compressing** gives back most of the RAM of an Electron app you keep open but are not looking at.
  See below.

## Compressing apps you are not looking at

A minimised Electron app keeps hundreds of MiB ready for a window nobody sees. Positron calls the
documented [`EmptyWorkingSet`](https://learn.microsoft.com/windows/win32/api/psapi/nf-psapi-emptyworkingset)
on each of its processes. Windows then compresses that memory, normally still in RAM, and hands each page
back the moment the app touches it. The app keeps running and is never closed, suspended or limited.

The tray app does this by itself only when **all** of these are true:

| Rule | Why |
|---|---|
| It is an Electron app, found by the same evidence as in a scan | Windows components and browsers are never touched |
| Every window has been minimised or hidden for 5 minutes | Never an app you can see |
| RAM is above your target | With RAM to spare there is nothing to gain |
| It uses at least 100 MiB and under 3% of one processor | A small app is not worth it, a busy one would take the memory straight back |
| It is not playing or recording sound | It may be in a call |
| The PC is on mains power and at most half busy | Compressing costs processor time |
| Windows memory compression is on | Otherwise the memory would go to the disk |

It compresses one app a minute at most, and each app once until you have had it open again for 30 seconds.
Nothing is repeated on a timer. Pausing Positron or changing these settings also stops one that is about to
start. You can turn it off, or leave out single apps, in the tray menu or with
`positron settings compress`. `positron compress` does it now and skips only the 5 minutes and the rules
about size, load, target and battery.

When Windows does not say whether an app is visible or using sound, Positron leaves that app alone.

**What it costs.** Windows spends about 7 seconds of processor time, spread over 10 seconds, to compress a
large app. When you open the app again, its window took 135 ms to draw instead of 50 ms in the worst case
we could create. [Numbers](results.md#compressing-a-minimised-app)

**What it does not do.** It does not lower the app's commit, and the app's own figure in Task Manager falls
much further than the RAM you get back, because Windows keeps the compressed copy. Chromium once did the same to its own
background processes and [removed it in 2023](https://chromium.googlesource.com/chromium/src/+/c5ebaaecf4b86ade4957c1870f9e698f6a349c3c),
because it was bad for performance. That is why Positron waits, does it once and stays out of the way when
RAM is not short.

**Tried and left out.** A lower memory priority gave no extra benefit. Starting apps with V8's
`--optimize-for-size` or `--memory-saver-mode` used about 9% less RAM but about 30% more processor time.
Turning off sandboxes, opening debugging ports, injecting code, suspending processes and hard memory limits
were ruled out, because they weaken an app's security or can break it.

## Safety

- Positron runs as you, without administrator rights, a service or network code.
- To compress an app it asks Windows for two rights only: to read basic facts about the process and to
  set its memory quota. With them it cannot read or change what is in an app, end it or start anything in it.
- It holds a handle to each process and checks its start time and program first, so a new process with a
  reused number cannot be hit by mistake.
- It asks Windows which programs have an active sound session. It never opens a microphone or a sound stream.
- An app that runs as administrator is out of reach, and Positron leaves it that way.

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
- **75% is a time to act, not a limit.** No program can safely promise a maximum. Positron does not flush
  Windows' caches, change the page file or empty working sets on a timer, because that moves the cost
  elsewhere.
- **Moving to the web does not free everything the desktop app used.** Part of it moves into the browser. Only
  `positron compare` shows the net effect: three pairs in alternating order, 30 s to settle and 60 s of
  samples each, measured across the whole PC. It answers "inconclusive" when the trials disagree or vary
  too much. With six pairs or more (`--trials 10`) it also gives a 95% interval for the median, and
  reports a difference only when that whole interval is more than 50 MiB from zero.
