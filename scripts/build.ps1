# Builds the release programs and the installer.
#   powershell -ExecutionPolicy Bypass -File scripts\build.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$target = Join-Path $root 'target\x86_64-pc-windows-msvc\release'
Push-Location $root
try {
    # Machine paths would otherwise end up inside the programs.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        '-Ctarget-feature=+crt-static'
        "--remap-path-prefix=$root=positron"
        "--remap-path-prefix=$cargoHome=cargo"
        '-Clink-arg=/Brepro'
    ) -join [char]0x1f

    cargo build --release --locked --target x86_64-pc-windows-msvc -p positron
    if ($LASTEXITCODE -ne 0) { throw 'The programs did not build.' }

    $env:POSITRON_PAYLOAD = $target
    cargo build --release --locked --target x86_64-pc-windows-msvc -p positron-setup
    if ($LASTEXITCODE -ne 0) { throw 'The installer did not build.' }

    $dist = Join-Path $root 'dist'
    New-Item -ItemType Directory -Force $dist | Out-Null
    Copy-Item (Join-Path $target 'positron-setup.exe') (Join-Path $dist 'PositronSetup.exe') -Force
    $files = @('positron.exe', 'positron-tray.exe' | ForEach-Object { Join-Path $target $_ }) + (Join-Path $dist 'PositronSetup.exe')
    foreach ($file in $files) {
        $item = Get-Item $file
        '{0,-20} {1,8:N0} bytes  SHA-256 {2}' -f $item.Name, $item.Length, (Get-FileHash $file -Algorithm SHA256).Hash
    }
}
finally {
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS, Env:POSITRON_PAYLOAD -ErrorAction SilentlyContinue
    Pop-Location
}
