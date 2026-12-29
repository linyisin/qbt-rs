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

# Finds the window by its title: MainWindowHandle can also be winit's invisible helper window, which has none.
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class Windows {
    delegate bool Callback(IntPtr window, IntPtr parameter);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback, IntPtr parameter);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    public static IntPtr Of(int process) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((window, _) => {
            uint owner; var title = new StringBuilder(200);
            GetWindowThreadProcessId(window, out owner);
            GetWindowText(window, title, title.Capacity);
            if (owner == process && IsWindowVisible(window) && title.ToString().Contains("qbt-rs")) found = window;
            return found == IntPtr.Zero;
        }, IntPtr.Zero);
        return found;
    }
    public static void Close(int process) { PostMessage(Of(process), 0x10, IntPtr.Zero, IntPtr.Zero); }
}
'@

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
        if (([Windows]::Of($process.Id) -ne [IntPtr]::Zero) -eq $wanted) { return $true }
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

# Start-Process: PowerShell doesn't wait for the release build otherwise, which is a window program.
function Install($what) {
    $p = Start-Process $Exe -ArgumentList '--install' -PassThru -NoNewWindow -Wait
    Check $what ($p.ExitCode -eq 0)
}
# The program must not need files that aren't part of Windows.
if ($Exe -match 'release') {
    $bytes = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes((Resolve-Path $Exe)))
    Check 'no Visual C++ runtime needed' ($bytes -notmatch '(?i)vcruntime140')
}
Install 'install'
Check 'files are installed' ((Test-Path $installed) -and (Test-Path $shortcut))
$target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
Check "shortcut points to the program ($target)" ($target -eq $installed)
$command = (Get-ItemProperty 'HKCU:\Software\Classes\magnet\shell\open\command').'(default)'
Check "magnet links open qbt-rs ($command)" ($command -eq "`"$installed`" -- `"%1`"")
Check 'the program has an icon and a version' ((Get-Item $installed).VersionInfo.FileDescription -eq 'qbt-rs')

Run 'window with sample data' @('--seed', '1', '--screenshot', "$out\windows.png")
Check 'screenshot' ((Get-Item "$out\windows.png").Length -gt 0)

# It should end about a second after the screenshot. If it doesn't, show what every thread is doing.
$p = Start-Process $installed -ArgumentList ($engine + '--screenshot', "$out\windows-engine.png") -PassThru -NoNewWindow
$null = $p.Handle
for ($i = 0; $i -lt 60 -and -not (Test-Path "$out\windows-engine.png"); $i++) { Start-Sleep 1 }
$cdb = "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\cdb.exe"
$quick = $p.WaitForExit(4000)
if (-not $quick -and (Test-Path $cdb)) {
    & $cdb -p $p.Id -c '~*k 40; qd' | Out-File "$out\threads.txt" -Encoding utf8
    Get-Content "$out\threads.txt" | Select-String 'qbt_rs!|Id: ' | Select-Object -First 150 | Write-Host
}
Check 'engine ends by itself' $quick
Check "engine succeeds (exit code $($p.ExitCode))" ($p.ExitCode -eq 0)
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
[Windows]::Close($first.Id)
Check 'the window closes, qbt-rs keeps running' (HasWindow $first $false)
Run 'starting it again' $engine
Check 'the window is back' (HasWindow $first $true)

# Updating works while it is running; so does removing it.
Install 'install while running'
Stop-Process $first
$first.WaitForExit()
Run 'uninstall' @('--uninstall')
Check 'nothing is left' (-not (Test-Path $installed) -and -not (Test-Path $shortcut) -and
    -not (Test-Path 'HKCU:\Software\Classes\magnet') -and -not (Test-Path 'HKCU:\Software\qbt-rs'))
Write-Host 'all passed'
exit 0
