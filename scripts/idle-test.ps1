# Measures the tray app while it watches RAM: private working set and CPU time.
#   powershell -ExecutionPolicy Bypass -File scripts\idle-test.ps1 [-Minutes 10] [-Target 95]
# With a target below the current RAM use, the run also includes one full scan and
# one notification. Settings are kept in a temporary folder, not the user's own.
param(
    [string]$Tray = (Join-Path (Split-Path $PSScriptRoot -Parent) 'target\x86_64-pc-windows-msvc\release\positron-tray.exe'),
    [ValidateRange(1, 600)][int]$Minutes = 10,
    [ValidateRange(50, 95)][int]$Target = 95
)
$ErrorActionPreference = 'Stop'
if (Get-Process positron-tray -ErrorAction SilentlyContinue) { throw 'Exit the running Positron first.' }
Add-Type -Namespace Win32 -Name Native -MemberDefinition @'
[DllImport("kernel32.dll")] public static extern bool QueryProcessCycleTime(IntPtr process, out ulong cycles);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string className, string title);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
'@
function Get-Cycles { $c = [uint64]0; [void][Win32.Native]::QueryProcessCycleTime($process.Handle, [ref]$c); $c }

$config = Join-Path $env:TEMP "positron-idle-$PID"
New-Item -ItemType Directory $config | Out-Null
$env:POSITRON_CONFIG_DIR = $config
$process = $null
try {
    & (Join-Path (Split-Path $Tray -Parent) 'positron.exe') settings target $Target | Out-Null
    $process = Start-Process $Tray -ArgumentList '--login' -PassThru
    $null = $process.Handle
    Start-Sleep -Seconds 5
    $cores = [Environment]::ProcessorCount
    $hertz = 1e6 * (Get-ItemProperty 'HKLM:\HARDWARE\DESCRIPTION\System\CentralProcessor\0').'~MHz'
    $process.Refresh()
    $cpu = $process.TotalProcessorTime.TotalMilliseconds
    $cycles = Get-Cycles
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $private = @(); $used = @()
    while ($clock.Elapsed.TotalMinutes -lt $Minutes) {
        Start-Sleep -Seconds 15
        $row = Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$($process.Id)"
        if (-not $row) { throw 'The tray app ended during the test.' }
        $private += [double]$row.WorkingSetPrivate / 1MB
        $os = Get-CimInstance Win32_OperatingSystem
        $used += 100 * (1 - $os.FreePhysicalMemory / $os.TotalVisibleMemorySize)
    }
    $seconds = $clock.Elapsed.TotalSeconds
    $cycles = (Get-Cycles) - $cycles
    $process.Refresh()
    $cpu = $process.TotalProcessorTime.TotalMilliseconds - $cpu
    $p = $private | Measure-Object -Minimum -Maximum -Average
    $u = $used | Measure-Object -Minimum -Maximum
    # Windows samples CPU time by clock ticks and can miss very short work, so the
    # processor's cycle count is reported as well.
    $byTime = 100 * $cpu / 1000 / $seconds / $cores
    $byCycles = 100 * $cycles / $hertz / $seconds / $cores
    'Target {0}%, {1:N0} s, {2} logical processors, PC RAM use {3:N0}-{4:N0}%' -f $Target, $seconds, $cores, $u.Minimum, $u.Maximum
    'Private working set  min {0:N2}  average {1:N2}  max {2:N2}  last {3:N2} MiB  ({4} samples)' -f $p.Minimum, $p.Average, $p.Maximum, $private[-1], $private.Count
    'Private commit       {0:N2} MiB' -f ($process.PrivateMemorySize64 / 1MB)
    'CPU time             {0:N0} ms = {1:N5}% of all processors' -f $cpu, $byTime
    'CPU cycles           {0:N0} = {1:N5}% of all processors, {2:N4}% of one' -f $cycles, $byCycles, ($byCycles * $cores)
    'Handles {0}, threads {1}' -f $process.HandleCount, $process.Threads.Count
    if ($p.Maximum -lt 10 -and [Math]::Max($byTime, $byCycles) -lt 0.1) { 'PASS  under 10 MiB and 0.1% CPU' } else { 'FAIL  over 10 MiB or 0.1% CPU'; exit 1 }
}
finally {
    if ($process -and -not $process.HasExited) {
        # Ask the tray app to exit, as setup does.
        $window = [Win32.Native]::FindWindowW('PositronRamTray', [NullString]::Value)
        if ($window -ne [IntPtr]::Zero) { [void][Win32.Native]::PostMessageW($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
        if (-not $process.WaitForExit(5000)) { Write-Warning "The tray app (process $($process.Id)) is still running." }
    }
    Remove-Item Env:POSITRON_CONFIG_DIR
    Remove-Item $config -Recurse -Force
}
