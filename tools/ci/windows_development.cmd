@echo off
rem SPDX-License-Identifier: GPL-3.0-or-later
rem PR verification only. Both the ordinary route and paired trial use this command.
setlocal
if not "%GITHUB_EVENT_NAME%"=="pull_request" exit /b 1
for /f "usebackq tokens=*" %%i in (`"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSROOT=%%i"
if not defined VSROOT exit /b 1
call "%VSROOT%\Common7\Tools\VsDevCmd.bat" -arch=x64 -host_arch=x64 -vcvars_ver=14.44 || exit /b 1
rustc -vV || exit /b 1
set "CMAKE_BUILD_PARALLEL_LEVEL=3"
set "CARGO_BUILD_JOBS=3"
python -I -B tools/package/player.py --revision HEAD --tests --out "%RUNNER_TEMP%\player" || exit /b 1
exit /b 0
