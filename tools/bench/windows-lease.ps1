# SPDX-License-Identifier: GPL-3.0-or-later

function Invoke-Pinch64Benchmark {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [scriptblock] $Run,

        [ValidateRange(0, 86400)]
        [int] $WaitSeconds = 0
    )

    if ($env:OS -ne 'Windows_NT') {
        throw 'Load this helper in Windows PowerShell, including powershell.exe from WSL.'
    }

    $mutex = [System.Threading.Mutex]::new($false, 'Global\Pinch64.Benchmark')
    $acquired = $false
    try {
        try {
            $acquired = $mutex.WaitOne([TimeSpan]::FromSeconds($WaitSeconds))
        } catch [System.Threading.AbandonedMutexException] {
            $acquired = $true
            Write-Warning 'The previous benchmark launcher exited while holding the lease.'
        }
        if (!$acquired) {
            throw 'Another launcher holds the Pinch64 benchmark lease.'
        }

        & $Run
    } finally {
        if ($acquired) {
            $mutex.ReleaseMutex()
        }
        $mutex.Dispose()
    }
}
