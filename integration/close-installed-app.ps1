param([Parameter(Mandatory = $true)][string]$AppExe)

$ErrorActionPreference = 'Stop'
$session = (Get-Process -Id $PID).SessionId
$processName = [IO.Path]::GetFileNameWithoutExtension($AppExe)

try {
    foreach ($process in [Diagnostics.Process]::GetProcessesByName($processName)) {
        try {
            # Keep the handle open while checking and stopping this instance.
            $null = $process.Handle
            if ($process.MainModule.FileName -ne $AppExe) { continue }
            if ($process.CloseMainWindow() -and $process.WaitForExit(5000)) { continue }
            if (-not $process.HasExited) { $process.Kill() }
            if (-not $process.WaitForExit(5000)) {
                throw "NZXT Ctrl process $($process.Id) did not exit."
            }
        } catch {
            # The sensor service runs separately in session 0. A process
            # may also exit before its path or handle can be queried.
            if ($process.SessionId -eq $session -and -not $process.HasExited) { throw }
        } finally {
            $process.Dispose()
        }
    }

    # Check that Windows allows write access before uninstall deletes files.
    if ([IO.File]::Exists($AppExe)) {
        [IO.File]::Open($AppExe, 'Open', 'Write', 'None').Dispose()
    }
    exit 0
} catch {
    Write-Error -ErrorRecord $_ -ErrorAction Continue
    exit 1
}
