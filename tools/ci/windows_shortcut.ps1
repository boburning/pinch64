# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$player = Start-Process "$env:RUNNER_TEMP\Pinch64 stage\pinch64.exe" -ArgumentList '--fulscreen' -PassThru
try {
  $timer = [Diagnostics.Stopwatch]::StartNew()
  while ($player.MainWindowTitle -cnotlike 'Pinch64 can*t start') {
    if ($player.HasExited) { throw "Exit $($player.ExitCode) without a window" }
    if ($timer.Elapsed.TotalSeconds -gt 30) { throw "No message, but '$($player.MainWindowTitle)'" }
    Start-Sleep -Milliseconds 200
    $player.Refresh()
  }
  Write-Host $player.MainWindowTitle
  if (!$player.CloseMainWindow() -or !$player.WaitForExit(15000)) { throw 'The message did not close' }
  if ($player.ExitCode -ne 2) { throw "Exit $($player.ExitCode)" }
} finally {
  if (!$player.HasExited) { $player.Kill(); $player.WaitForExit() }
  $player.Dispose()
}
