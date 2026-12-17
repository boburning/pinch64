# SPDX-License-Identifier: GPL-3.0-or-later

# Run inside Invoke-Pinch64Benchmark, after exporting the first paused report.
# Invoke only this player's two UI Automation actions. The operator drives.
function Measure-Pinch64Interval {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [System.Diagnostics.Process] $Player,
        [Parameter(Mandatory = $true)]
        [ValidateRange(1, 3600)]
        [int] $Seconds
    )

    $ErrorActionPreference = 'Stop'
    if ($env:OS -ne 'Windows_NT' -or ![System.Diagnostics.Stopwatch]::IsHighResolution) {
        throw 'Run in Windows PowerShell with a high-resolution performance counter.'
    }
    Add-Type -AssemblyName UIAutomationClient
    Add-Type -AssemblyName UIAutomationTypes
    $Player.Refresh()
    if ($Player.HasExited -or $Player.ProcessName -ne 'pinch64' -or $Player.MainWindowHandle -eq 0) {
        throw 'Select the installed Pinch64 player with a visible window.'
    }
    $window = [System.Windows.Automation.AutomationElement]::FromHandle($Player.MainWindowHandle)

    function Wait-Pinch64Action([string] $Label) {
        $condition = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::NameProperty, $Label)
        $timer = [System.Diagnostics.Stopwatch]::StartNew()
        do {
            $button = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
            if ($button -and $button.Current.ProcessId -eq $Player.Id -and
                $button.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button -and
                $button.Current.IsEnabled -and !$button.Current.IsOffscreen) {
                return $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
            }
            Start-Sleep -Milliseconds 10
        } while ($timer.Elapsed.TotalSeconds -lt 10 -and !$Player.HasExited)
        throw "Could not confirm the enabled $Label button. Discard this interval and check the player."
    }

    function Confirm-Pinch64Focus {
        $focus = [System.Windows.Automation.AutomationElement]::FocusedElement
        if ($Player.HasExited -or !$focus -or $focus.Current.ProcessId -ne $Player.Id) {
            throw 'The player lost focus. Discard this interval and check the player.'
        }
    }

    Write-Host 'Return focus to the paused game. Play starts in five seconds.'
    Start-Sleep -Seconds 5
    $resume = Wait-Pinch64Action 'Resume game'
    Confirm-Pinch64Focus
    $Player.Refresh()
    $cpu = $Player.TotalProcessorTime
    $resumeSent = [System.Diagnostics.Stopwatch]::GetTimestamp()
    $resume.Invoke()
    $pause = Wait-Pinch64Action 'Pause'
    $playing = [System.Diagnostics.Stopwatch]::GetTimestamp()

    Start-Sleep -Seconds $Seconds
    Confirm-Pinch64Focus
    $pauseSent = [System.Diagnostics.Stopwatch]::GetTimestamp()
    $pause.Invoke()
    $null = Wait-Pinch64Action 'Resume game'
    $paused = [System.Diagnostics.Stopwatch]::GetTimestamp()
    $Player.Refresh()
    [pscustomobject]@{
        Qpc = @([System.Diagnostics.Stopwatch]::Frequency, $resumeSent, $playing, $pauseSent, $paused)
        ProcessCpuSeconds = ($Player.TotalProcessorTime - $cpu).TotalSeconds
    }
}
