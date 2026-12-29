# UI smoke test: launches the debug build, drives it with keystrokes, and checks
# the files it writes. Needs an unlocked interactive Windows desktop.
#   cargo build -p app; powershell -File tools/ui-smoke.ps1
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\uilib.ps1"
$work = Join-Path $env:TEMP "sharedboard-smoke-$(Get-Random)"
New-Item -ItemType Directory -Force "$work\proj", "$work\shots" | Out-Null
$env:SB_OUT = "$work\shots"
$env:APPDATA = "$work\appdata"          # isolate settings and keybindings
$proj = "$work\proj"
$failed = 0
function Check($name, $ok) { if ($ok) { "PASS  $name" } else { "FAIL  $name"; $script:failed++ } }

[IO.File]::WriteAllText("$proj\a.txt", "foo bar foo`nfoo2 foo`n")
[IO.File]::WriteAllText("$proj\b.txt", "beta`n")
Start-App $proj
try {
    # 1. Quick open, type, save.
    Keys "^p" 400; Keys "b.txt{ENTER}" 500
    Keys "XY" 300; Keys "^s" 600
    Check "quick-open + edit + save" ([IO.File]::ReadAllText("$proj\b.txt") -eq "XYbeta`n")

    # 2. Find/replace all in file.
    Keys "^p" 400; Keys "a.txt{ENTER}" 500
    Keys "^h" 500; Keys "foo" 300; Keys "{TAB}" 300; Keys "Z" 300; Keys "^{ENTER}" 500; Keys "^s" 600
    Check "replace all in file" ([IO.File]::ReadAllText("$proj\a.txt") -eq "Z bar Z`nZ2 Z`n")

    # 3. New file through the palette prompt.
    Keys "^+p" 500; Keys "explorer: new file" 400; Keys "{ENTER}" 500; Keys "made.txt{ENTER}" 800
    Check "explorer new file" (Test-Path "$proj\made.txt")

    # 4. Project search and replace (needs a confirming second Enter).
    Keys "^+f" 500; Keys "Z{ENTER}" 1200; Keys "{TAB}" 300; Keys "Q{ENTER}" 800; Keys "{ENTER}" 1500
    Check "project replace" ([IO.File]::ReadAllText("$proj\a.txt") -eq "Q bar Q`nQ2 Q`n")

    # 5. External change reloads a clean file.
    Keys "{ESC}" 300; Keys "^p" 400; Keys "a.txt{ENTER}" 500
    Start-Sleep 1; [IO.File]::WriteAllText("$proj\a.txt", "changed outside`n"); Start-Sleep 4
    Keys "^a" 200; Keys "^c" 300; Keys "^n" 400; Keys "^v" 400
    Shot "external-reload" | Out-Null
    Check "window still responsive after reload" (-not $script:p.HasExited)
}
finally {
    Stop-App
}
"Screenshots: $work\shots"
if ($failed) { "$failed check(s) failed"; exit 1 } else { "all checks passed" }
