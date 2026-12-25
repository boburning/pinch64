# SPDX-License-Identifier: GPL-3.0-or-later
# Run against the single archive produced by this job, outside its build tree.
$ErrorActionPreference = 'Stop'
$env:SLINT_BACKEND = 'winit-software'
$env:SLINT_DEBUG_PERFORMANCE = 'refresh_lazy,console'
$env:SDL_AUDIO_DRIVER = 'dummy'
Set-StrictMode -Version Latest
$packages = @(Get-ChildItem "$env:RUNNER_TEMP\player\pinch64-player-*.zip" -File)
if ($packages.Count -ne 1) { throw "Expected one player archive" }
python -I -B tools/package/check_player.py $packages[0].FullName
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Set-Location $env:RUNNER_TEMP
$stage = "$env:RUNNER_TEMP\Pinch64 stage"
Expand-Archive -LiteralPath $packages[0].FullName -DestinationPath $stage
$work = New-Item -ItemType Directory -Path "$env:RUNNER_TEMP\other folder"
$stderr = Join-Path $work.FullName 'slint.log'
$player = Start-Process "$stage\pinch64.exe" -ArgumentList '--profile isolated' -WorkingDirectory $work.FullName -RedirectStandardError $stderr -PassThru
try {
  $timer = [Diagnostics.Stopwatch]::StartNew()
  while ($player.MainWindowTitle -cne 'Pinch64') {
    if ($player.HasExited) { throw "Early exit $($player.ExitCode)" }
    if ($timer.Elapsed.TotalSeconds -gt 30) { throw 'No player Home window' }
    Start-Sleep -Milliseconds 200
    $player.Refresh()
  }
  foreach ($name in 'vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll') {
    $path = ($player.Modules | Where-Object ModuleName -eq $name).FileName
    if ($path -ine (Join-Path $stage $name)) { throw "Expected installed $name, got '$path'" }
    Write-Host $path
  }
  if (!$player.CloseMainWindow() -or !$player.WaitForExit(15000)) { throw 'Home did not close' }
  if ($player.ExitCode -ne 0) { throw "Exit $($player.ExitCode)" }
  $reports = @(Get-Content $stderr | Where-Object { $_.StartsWith('Slint: Build config: ') })
  if (!$reports.Count -or ($reports -cnotmatch '; Backend: software$')) {
    throw 'Did not observe the Slint software renderer'
  }
  Write-Host 'Observed the Slint software renderer'
} finally {
  if (!$player.HasExited) { $player.Kill(); $player.WaitForExit() }
  $player.Dispose()
}
