# Build a release and package it as dist\Cairn-<version>-win64.zip
#   powershell -ExecutionPolicy Bypass -File tools\package.ps1
# The zip holds cairn.exe, install.ps1, uninstall.ps1 and the docs. The exe is built with the
# static C runtime, so the target PC needs no Visual C++ redistributable.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
$name = "Cairn-$version-win64"
$dist = Join-Path $root 'dist'
$stage = Join-Path $dist $name

$env:RUSTFLAGS = '-C target-feature=+crt-static'
$env:CARGO_TARGET_DIR = Join-Path $root 'target\dist'
Write-Host "Building Cairn $version (release, static CRT)..."
cargo build --release -p app
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item (Join-Path $env:CARGO_TARGET_DIR 'release\cairn.exe') $stage
Copy-Item "$PSScriptRoot\install.ps1", "$PSScriptRoot\uninstall.ps1", "$root\README.md" $stage

$zip = Join-Path $dist "$name.zip"
Remove-Item $zip -ErrorAction SilentlyContinue
Compress-Archive -Path "$stage\*" -DestinationPath $zip
$size = [math]::Round((Get-Item $zip).Length / 1MB, 1)
Write-Host "Created $zip ($size MB)"
