"""Compares desktop VS Code with vscode.dev in Chrome, using "positron compare".

    python scripts/benchmark.py <positron.exe> <Code.exe> <output folder>

Made for a clean PC, such as GitHub's Windows runners: it opens and closes Chrome
windows and VS Code by itself. Both versions show a new window with the Welcome
page. The number of pairs was fixed before the first ten-pair run.
"""
import ctypes
import json
import os
import subprocess
import sys
import time
from ctypes import wintypes

user32 = ctypes.WinDLL("user32")
WEB = "https://vscode.dev/"
TRIALS = "10"
WM_CLOSE = 0x10


def windows(program):
    """Visible top-level windows of a program, as (handle, title)."""
    kernel32 = ctypes.WinDLL("kernel32")
    kernel32.OpenProcess.restype = wintypes.HANDLE
    found = []

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def visit(window, _):
        title = ctypes.create_unicode_buffer(300)
        user32.GetWindowTextW(window, title, 300)
        if user32.IsWindowVisible(window) and title.value:
            pid, path, size = wintypes.DWORD(), ctypes.create_unicode_buffer(1024), wintypes.DWORD(1024)
            user32.GetWindowThreadProcessId(window, ctypes.byref(pid))
            process = kernel32.OpenProcess(0x1000, False, pid)
            if process:
                kernel32.QueryFullProcessImageNameW(wintypes.HANDLE(process), 0, path, ctypes.byref(size))
                kernel32.CloseHandle(wintypes.HANDLE(process))
                if os.path.basename(path.value).lower() == program:
                    found.append((window, title.value))
        return True

    user32.EnumWindows(visit, 0)
    return found


def wait(what, ready, seconds=60):
    end = time.time() + seconds
    while not ready():
        if time.time() > end:
            sys.exit(f"Gave up waiting: {what}")
        time.sleep(0.5)


def close(program, wanted=lambda title: True):
    def left():
        return [w for w, title in windows(program) if wanted(title)]

    for window in left():
        user32.PostMessageW(wintypes.HWND(window), WM_CLOSE, 0, 0)
    wait(f"{program} to close", lambda: not left())
    time.sleep(3)


def is_web(title):
    return "Visual Studio Code" in title or "vscode.dev" in title


def main():
    positron, code, out = map(os.path.abspath, sys.argv[1:4])
    chrome = os.path.join(os.environ["ProgramFiles"], r"Google\Chrome\Application\chrome.exe")
    os.makedirs(out, exist_ok=True)
    env = dict(os.environ, POSITRON_CONFIG_DIR=os.path.join(out, "config"))
    data = os.path.join(out, "vscode-data")
    # The web version has no first-run sign-in screen, so turn off the desktop one.
    os.makedirs(os.path.join(data, "User"), exist_ok=True)
    with open(os.path.join(data, "User", "settings.json"), "w") as file:
        json.dump({"workbench.welcomePage.experimentalOnboarding": False}, file)

    def desktop():
        subprocess.Popen([code, "--user-data-dir", data, "--new-window"])
        wait("VS Code", lambda: windows("code.exe"))

    def web():
        subprocess.Popen([chrome, "--new-window", WEB])
        wait("vscode.dev", lambda: any(is_web(t) for _, t in windows("chrome.exe")))

    subprocess.run([positron, "settings", "browser", "chrome"], env=env, check=True)
    subprocess.Popen([chrome, "--no-first-run", "--no-default-browser-check", "about:blank"])
    wait("Chrome", lambda: windows("chrome.exe"))
    # Open each version once before measuring, so no trial pays for first-run work.
    desktop()
    web()
    time.sleep(45)
    print("Windows during warm-up:", windows("code.exe"), windows("chrome.exe"), flush=True)
    close("code.exe")
    close("chrome.exe", is_web)

    command = [positron, "compare", "vscode", "--trials", TRIALS]
    command += ["--csv", os.path.join(out, "readings.csv")]
    run = subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
    log, line, case = b"", b"", None
    while char := run.stdout.read(1):
        log += char
        line += char
        sys.stdout.buffer.write(char)
        sys.stdout.flush()
        if line.endswith(b" version\n"):
            case = desktop if b"desktop" in line else web
        elif line.endswith(b"[y/n, q to stop] "):
            if b"with everything else left" in line and case:
                # Two trials in a row can use the same version, so always start from neither.
                close("code.exe")
                close("chrome.exe", is_web)
                case()
                time.sleep(5)
                found = (len(windows("code.exe")), sum(is_web(t) for _, t in windows("chrome.exe")))
                if found != ((1, 0) if case is desktop else (0, 1)):
                    sys.exit(f"Wrong windows are open (desktop, web): {found}")
                case = None
            elif b"Fix it" in line:
                sys.exit("Positron found a problem, so this run is not valid.")
            run.stdin.write(b"y\n")
            line = b""
        elif char == b"\n":
            line = b""
    with open(os.path.join(out, "report.txt"), "wb") as file:
        file.write(log[log.rfind(b"\nVisual Studio Code desktop compared"):].strip() + b"\n")
    sys.exit(run.wait())


main()
