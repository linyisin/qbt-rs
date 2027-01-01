# qbt-rs: read the window the way a screen reader does (UI Automation), and press a button through it (for CI).
# SPDX-License-Identifier: GPL-3.0-or-later
#
#   powershell packaging/windows/read-window.ps1 target/debug/qbt-rs.exe
#
# Sample data only. ASCII only, see smoke-test.ps1.
param([Parameter(Mandatory)] [string] $Exe)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$all = [Windows.Automation.Condition]::TrueCondition
$kind = [Windows.Automation.ControlType]

$p = Start-Process (Resolve-Path $Exe) -ArgumentList '--seed', '5', '--no-tray' -PassThru
try {
    $root = [Windows.Automation.AutomationElement]::RootElement
    $mine = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $p.Id)
    function Elements {
        foreach ($window in $root.FindAll('Children', $mine)) { $window.FindAll('Descendants', $all) }
    }
    # The first question only tells qbt-rs that somebody is listening.
    for ($i = 0; $i -lt 30; $i++) {
        $found = @(Elements)
        $rows = @($found | Where-Object { $_.Current.ControlType -eq $kind::ListItem })
        if ($rows.Count -gt 0) { break }
        if ($p.HasExited) { throw "qbt-rs ended: $($p.ExitCode)" }
        Start-Sleep 1
    }
    $found | Select-Object -First 60 | ForEach-Object {
        $r = $_.Current.BoundingRectangle
        Write-Host ("{0} '{1}' {2},{3} {4}x{5}" -f $_.Current.ControlType.ProgrammaticName, $_.Current.Name, $r.X, $r.Y, $r.Width, $r.Height)
    }
    if ($rows.Count -eq 0) { throw 'no torrents in the tree' }
    $settings = $found | Where-Object { $_.Current.ControlType -eq $kind::Button -and $_.Current.Name -match 'Alt\+O' } | Select-Object -First 1
    if (-not $settings) { throw 'no settings button' }
    $settings.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    for ($i = 0; $i -lt 10; $i++) {
        $boxes = @(Elements | Where-Object { $_.Current.ControlType -eq $kind::CheckBox })
        if ($boxes.Count -gt 0) { break }
        Start-Sleep 1
    }
    if ($boxes.Count -eq 0) { throw 'the settings did not open' }
    Write-Host "ok: $($rows.Count) torrents, $($boxes.Count) check boxes in the settings"
} finally {
    if (-not $p.HasExited) { Stop-Process $p }
}
