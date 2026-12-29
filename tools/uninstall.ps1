# Remove Cairn (the program and its Start Menu shortcut). Your settings in %APPDATA%\Cairn are kept.
param([string]$InstallDir = $PSScriptRoot, [switch]$NoShortcut)
$ErrorActionPreference = 'Stop'
if (-not $NoShortcut) {
    Remove-Item (Join-Path ([Environment]::GetFolderPath('Programs')) 'Cairn.lnk') -ErrorAction SilentlyContinue
}
# This script lives in the install folder, so delete the rest and then ourselves after exit.
Get-ChildItem $InstallDir -File | Where-Object { $_.Name -ne 'uninstall.ps1' } | Remove-Item -Force
Write-Host "Removed Cairn from $InstallDir. Delete the folder itself if you like; settings are in $env:APPDATA\Cairn."
