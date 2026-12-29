# qbt-rs: install, open a window, open torrents through Windows, quit and uninstall on a real Windows (for CI).
# SPDX-License-Identifier: GPL-3.0-or-later
#
#   packaging/windows/smoke-test.ps1 target/debug/qbt-rs.exe
#
# Installs to %LOCALAPPDATA%\Programs\qbt-rs and removes it again. The engine uses temporary folders, no DHT,
# UPnP or LSD, and torrents are added stopped. (ASCII only: Windows PowerShell 5 reads scripts without a BOM
# in the system's code page.)
param([Parameter(Mandatory)] [string] $Exe)
$ErrorActionPreference = 'Stop'

$repo = Resolve-Path "$PSScriptRoot/../.."
$out = "$repo/smoke-test"
$work = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
$installed = "$env:LOCALAPPDATA\Programs\qbt-rs\qbt-rs.exe"
$shortcut = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\qbt-rs.lnk"
$torrents = "$repo/rqbit/crates/librqbit/resources"
$engine = '--data-dir', "$work\data", '--download-dir', "$work\downloads", '--no-dht', '--no-upnp', '--no-lsd'
New-Item -ItemType Directory -Force $out, "$work\downloads" | Out-Null

function Check($what, $ok) {
    if ($ok) { Write-Host "ok: $what"; return }
    Get-Content "$work\data\logs\*.log" -Encoding utf8 -ErrorAction SilentlyContinue | Select-Object -Last 15 | Write-Host
    Copy-Item -Recurse "$work\data\logs" "$out\logs" -ErrorAction SilentlyContinue
    Get-Process qbt-rs -ErrorAction SilentlyContinue | Stop-Process -Force
    throw "failed: $what"
}
# Runs qbt-rs and waits for it to end.
function Run($what, [string[]] $arguments, $seconds = 60) {
    $p = Start-Process $installed -ArgumentList $arguments -PassThru -NoNewWindow
    $null = $p.Handle  # so that ExitCode is available afterwards
    Check "$what ends" ($p.WaitForExit($seconds * 1000))
    Check "$what succeeds (exit code $($p.ExitCode))" ($p.ExitCode -eq 0)
}
# Whether qbt-rs has a window ($true) or is only in the notification area ($false), within 20 seconds.
function HasWindow($process, $wanted) {
    for ($i = 0; $i -lt 20; $i++) {
        $process.Refresh()
        if ($process.HasExited) { return $false }
        if (($process.MainWindowHandle -ne 0) -eq $wanted) { return $true }
        Start-Sleep 1
    }
    return $false
}
function Added($count) {
    for ($i = 0; $i -lt 30; $i++) {
        if (@(Get-ChildItem "$work\data\session" -Filter *.torrent -ErrorAction SilentlyContinue).Count -eq $count) { return $true }
        Start-Sleep 1
    }
    return $false
}

& $Exe --install
Check 'install' ($LASTEXITCODE -eq 0)
Check 'files are installed' ((Test-Path $installed) -and (Test-Path $shortcut))
$target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
Check "shortcut points to the program ($target)" ($target -eq $installed)
$command = (Get-ItemProperty 'HKCU:\Software\Classes\magnet\shell\open\command').'(default)'
Check "magnet links open qbt-rs ($command)" ($command -eq "`"$installed`" -- `"%1`"")
Check 'the program has an icon and a version' ((Get-Item $installed).VersionInfo.FileDescription -eq 'qbt-rs')

Run 'window with sample data' @('--seed', '1', '--screenshot', "$out\windows.png")
Check 'screenshot' ((Get-Item "$out\windows.png").Length -gt 0)

Run 'engine' ($engine + '--screenshot', "$out\windows-engine.png")
# Add without a dialog, and don't start.
@'
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
db.executemany("INSERT OR REPLACE INTO settings VALUES (?, ?)", [("show_add_dialog", "0"), ("add_stopped", "1")])
db.commit()
'@ | python - "$work\data\qbt-rs.sqlite"
Check 'settings' ($LASTEXITCODE -eq 0)

$first = Start-Process $installed -ArgumentList ($engine + "$torrents/ubuntu-21.04-desktop-amd64.iso.torrent") -PassThru
Check 'torrent on the command line is added' (Added 1)
# The second one hands its torrent to the first one and ends.
Run 'second instance' ($engine + "$torrents/ubuntu-21.04-live-server-amd64.iso.torrent")
Check 'torrent of the second instance is added' (Added 2)
Check 'the first one is still running' (-not $first.HasExited)

# Closing the window leaves it in the notification area; starting it again brings the window back.
Check 'there is a window' (HasWindow $first $true)
$null = $first.CloseMainWindow()
Check 'the window closes, qbt-rs keeps running' (HasWindow $first $false)
Run 'starting it again' $engine
Check 'the window is back' (HasWindow $first $true)

# Updating works while it is running; so does removing it.
& $Exe --install
Check 'install while running' ($LASTEXITCODE -eq 0)
Stop-Process $first
$first.WaitForExit()
Run 'uninstall' @('--uninstall')
Check 'nothing is left' (-not (Test-Path $installed) -and -not (Test-Path $shortcut) -and
    -not (Test-Path 'HKCU:\Software\Classes\magnet') -and -not (Test-Path 'HKCU:\Software\qbt-rs'))
Write-Host 'all passed'
exit 0
