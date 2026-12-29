# Install Cairn for the current user (no administrator rights needed).
#   powershell -ExecutionPolicy Bypass -File install.ps1 [-InstallDir <folder>] [-NoShortcut]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\Cairn'),
    [switch]$NoShortcut
)
$ErrorActionPreference = 'Stop'
$exe = Join-Path $PSScriptRoot 'cairn.exe'
if (-not (Test-Path $exe)) { throw "cairn.exe not found next to this script ($PSScriptRoot)" }

New-Item -ItemType Directory -Force $InstallDir | Out-Null
Copy-Item $exe, (Join-Path $PSScriptRoot 'uninstall.ps1') $InstallDir -Force
Write-Host "Installed to $InstallDir"

if (-not $NoShortcut) {
    $programs = [Environment]::GetFolderPath('Programs')   # the Start Menu "Programs" folder
    $lnk = Join-Path $programs 'Cairn.lnk'
    $sh = New-Object -ComObject WScript.Shell
    $s = $sh.CreateShortcut($lnk)
    $s.TargetPath = Join-Path $InstallDir 'cairn.exe'
    $s.WorkingDirectory = $InstallDir
    $s.Description = 'Cairn code editor'
    $s.Save()
    Write-Host "Start Menu shortcut: $lnk"
}
Write-Host 'Done. Start Cairn from the Start Menu, or run cairn.exe <folder>.'
