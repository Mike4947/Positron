# Installs, upgrades and removes Positron for the current user, checking each step.
#   powershell -ExecutionPolicy Bypass -File scripts\verify-install.ps1 [-NextSetup <newer setup>]
# It refuses to run if Positron is already installed, and leaves nothing behind.
param(
    [string]$Setup = (Join-Path (Split-Path $PSScriptRoot -Parent) 'dist\PositronSetup.exe'),
    [string]$NextSetup = ''
)
$ErrorActionPreference = 'Stop'
$failed = 0
function Test-Step([string]$Name, [bool]$Ok) {
    if ($Ok) { "PASS  $Name" } else { "FAIL  $Name"; $script:failed++ }
}
function Wait-Until([scriptblock]$Condition, [int]$Seconds = 20) {
    $end = (Get-Date).AddSeconds($Seconds)
    while (-not (& $Condition)) {
        if ((Get-Date) -gt $end) { return $false }
        Start-Sleep -Milliseconds 200
    }
    $true
}
function Get-UserPath {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    try {
        $names = $key.GetValueNames()
        if ($names -notcontains 'Path') { return '<none>' }
        $value = $key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
        "$($key.GetValueKind('Path'))|$value"
    } finally { $key.Close() }
}
function Get-Tray { Get-Process positron-tray -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $tray } }
function Invoke-Setup([string]$File, [string[]]$Options) {
    # Not -Wait, which would also wait for the tray app that setup starts again.
    $process = Start-Process $File -ArgumentList (@('--silent') + $Options) -PassThru
    $null = $process.Handle
    if (-not $process.WaitForExit(60000)) { throw 'Setup did not finish within a minute.' }
    $process.ExitCode
}

$dir = Join-Path $env:LOCALAPPDATA 'Programs\Positron RAM'
$data = Join-Path $env:LOCALAPPDATA 'Positron RAM'
$cli = Join-Path $dir 'positron.exe'
$tray = Join-Path $dir 'positron-tray.exe'
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\PositronRAM'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$menu = [Environment]::GetFolderPath('Programs')
$menuLink = Join-Path $menu 'Positron.lnk'
$webLink = Join-Path $menu 'Slack (browser).lnk'
$shell = New-Object -ComObject WScript.Shell

if ((Test-Path $dir) -or (Test-Path $uninstall) -or (Test-Path $data) -or (Test-Path $webLink)) {
    throw 'Positron, its settings or a Slack browser shortcut already exist. Nothing was changed.'
}
$pathBefore = Get-UserPath
$menuBefore = @(Get-ChildItem $menu -Recurse | ForEach-Object FullName)
function Get-LoginEntries { (@((Get-Item $run -ErrorAction SilentlyContinue).Property) | Sort-Object) -join '|' }
$runBefore = Get-LoginEntries
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
"Administrator: $admin"

'--- Install'
Test-Step 'silent setup succeeds' ((Invoke-Setup $Setup @('--add-to-path')) -eq 0)
Test-Step 'only the two programs are installed' (((Get-ChildItem $dir).Name -join ',') -eq 'positron-tray.exe,positron.exe')
$entry = Get-ItemProperty $uninstall
$version = $entry.DisplayVersion
Test-Step "Windows lists it as $($entry.DisplayName) $version" ($entry.DisplayName -eq 'Positron')
Test-Step 'Start menu shortcut starts the tray app' ($shell.CreateShortcut($menuLink).TargetPath -eq $tray)
Test-Step 'login startup is off by default' ((Get-Item $run -ErrorAction SilentlyContinue).Property -notcontains 'PositronRAM')
$expected = if ($pathBefore -eq '<none>') { "ExpandString|$dir" } elseif ($pathBefore.EndsWith(';')) { "$pathBefore$dir;" } else { "$pathBefore;$dir" }
Test-Step 'Path gained exactly one entry' ((Get-UserPath) -eq $expected)
Test-Step 'setup did not start the tray app' (-not (Get-Tray))

'--- Use'
$json = & $cli scan --json | Out-String | ConvertFrom-Json
Test-Step "scan reports $($json.ram_used_percent)% RAM in use" ($LASTEXITCODE -eq 0 -and $json.ram_used_percent -gt 0)
Test-Step 'no Positron process remains after a scan' (-not (Get-Process positron -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $cli }))
& $cli settings target 80 | Out-Null
$apps = & $cli apps | Out-String
if ($apps -match 'Opens in') {
    & $cli shortcut add slack | Out-Null
    $link = $shell.CreateShortcut($webLink)
    Test-Step "browser shortcut starts $(Split-Path $link.TargetPath -Leaf) $($link.Arguments)" ($link.TargetPath -match '\\(chrome|msedge)\.exe$' -and $link.Arguments -eq 'https://slack.com/signin')
} else { 'SKIP  browser shortcut: no Chrome or Edge here' }
Start-Process $tray -ArgumentList '--login'
Test-Step 'tray app starts' (Wait-Until { Get-Tray })
Start-Sleep -Seconds 2
Start-Process $tray -ArgumentList '--login' -Wait
Test-Step 'a second copy exits' (@(Get-Tray).Count -eq 1)

'--- Upgrade while the tray app runs'
$before = (Get-Tray).Id
if (-not $NextSetup) {
    # Without a newer build, pretend that the installed one is older.
    Set-ItemProperty $uninstall DisplayVersion '0.0.1'
    $NextSetup = $Setup
}
Test-Step 'silent upgrade succeeds' ((Invoke-Setup $NextSetup @()) -eq 0)
$version = (Get-ItemProperty $uninstall).DisplayVersion
Test-Step "Windows lists version $version" ($version -ne '0.0.1' -and (& $cli version) -eq "positron $version")
Test-Step 'tray app was restarted' ((Wait-Until { Get-Tray }) -and (Get-Tray).Id -ne $before)
Test-Step 'settings were kept' ((& $cli settings | Out-String) -match 'RAM target\s+80%')
Test-Step 'no temporary files are left' ((Get-ChildItem $dir).Count -eq 2)
Set-ItemProperty $uninstall DisplayVersion '99.0.0'
Test-Step 'silent downgrade is refused' ((Invoke-Setup $Setup @()) -ne 0)
Set-ItemProperty $uninstall DisplayVersion $version

'--- Remove'
$command = (Get-ItemProperty $uninstall).QuietUninstallString
Test-Step 'quiet uninstall command is registered' ($command -eq "`"$tray`" --uninstall --silent")
Start-Process $tray -ArgumentList '--uninstall', '--silent' -Wait
Test-Step 'programs are gone' (Wait-Until { -not (Test-Path $dir) })
Test-Step 'Windows entry is gone' (Wait-Until { -not (Test-Path $uninstall) })
Test-Step 'tray app has exited' (-not (Get-Tray))
Test-Step 'settings are gone' (-not (Test-Path $data))
Test-Step 'Start menu is as before' (-not (Compare-Object $menuBefore @(Get-ChildItem $menu -Recurse | ForEach-Object FullName)))
Test-Step 'login entries are as before' ((Get-LoginEntries) -eq $runBefore)
$same = (Get-UserPath) -eq $pathBefore
Test-Step 'Path is exactly as before' $same
Test-Step 'temporary uninstaller is gone' (Wait-Until { -not (Get-ChildItem $env:TEMP -Filter 'positron-uninstall-*' -ErrorAction SilentlyContinue) })

if ($failed) { "`n$failed checks failed"; exit 1 }
"`nAll checks passed"
