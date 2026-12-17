param([switch]$Register, [switch]$RemoveMachine, [switch]$Confirmed, [string]$Version)

$ErrorActionPreference = 'Stop'
$root = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'NZXT-Ctrl'
if ($PSScriptRoot -ne $root) { throw 'Unexpected installation directory.' }
$app = Join-Path $root 'NZXT-Ctrl.exe'
$link = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'NZXT Ctrl.lnk'
$key = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\NZXT-Ctrl'
$ps = Join-Path $PSHOME 'powershell.exe'
$german = [Globalization.CultureInfo]::CurrentUICulture.TwoLetterISOLanguageName -eq 'de'
Add-Type -AssemblyName System.Windows.Forms

function Show-SetupDialog($de, $en, [switch]$Warning) {
    $text = if ($german) { $de } else { $en }
    if ($Warning) {
        [void][Windows.Forms.MessageBox]::Show($text, 'NZXT Ctrl', 'OK', 'Warning')
        return
    }
    return [Windows.Forms.MessageBox]::Show($text, 'NZXT Ctrl', 'YesNo', 'Question', 'Button2') -eq 'Yes'
}

function Close-InstalledApp {
    & $ps -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $root 'close-installed-app.ps1') -AppExe $app
    if ($LASTEXITCODE -ne 0) { throw 'NZXT Ctrl could not be closed.' }
}

function Remove-UserSettings {
    # Older per-user installations registered a separate entry in HKCU.
    $legacyKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\NZXT-Ctrl'
    $legacyDir = Join-Path $env:LOCALAPPDATA 'Programs\NZXT-Ctrl'
    if (Test-Path -LiteralPath $legacyKey) {
        $legacy = Get-ItemProperty -LiteralPath $legacyKey
        if ($legacy.DisplayName -eq 'NZXT Ctrl' -and $legacy.InstallLocation -eq $legacyDir -and
            -not (Test-Path -LiteralPath (Join-Path $legacyDir 'NZXT-Ctrl.exe')) -and
            -not (Test-Path -LiteralPath (Join-Path $legacyDir 'maintenance.ps1'))) {
            Remove-Item -LiteralPath $legacyKey
        }
    }
    $profiles = Join-Path $env:LOCALAPPDATA 'NZXT-Ctrl'
    if ((Test-Path -LiteralPath $profiles -PathType Container) -and
        (Show-SetupDialog "Profile und Einstellungen in $profiles dauerhaft löschen?" "Permanently delete profiles and settings in $profiles?")) {
        if ((Get-Item -LiteralPath $profiles -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected profile directory.' }
        Get-ChildItem -LiteralPath $profiles -File -Force |
            Where-Object { $_.Name -match '^profiles\.(json|[0-9]+\.tmp)$' } |
            ForEach-Object { [IO.File]::Delete($_.FullName) }
        if (-not (Get-ChildItem -LiteralPath $profiles -Force)) { [IO.Directory]::Delete($profiles) }
    }
    $run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    if (-not (Test-Path -LiteralPath $run)) { return }
    $entries = Get-ItemProperty -LiteralPath $run
    foreach ($name in 'NZXT Ctrl Battery Agent','NZXT Ctrl Fan Agent','NZXT Ctrl Lighting') {
        $command = $entries.$name
        if ($command -is [string] -and $command.StartsWith('"' + $app + '" ', [StringComparison]::OrdinalIgnoreCase)) {
            Remove-ItemProperty -LiteralPath $run -Name $name
        }
    }
}

try {
    if ($Register) {
        $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($link)
        $shortcut.TargetPath = $app
        $shortcut.WorkingDirectory = $root
        $shortcut.Save()
        New-Item -Path $key -Force | Out-Null
        Set-ItemProperty $key DisplayName 'NZXT Ctrl'
        Set-ItemProperty $key DisplayVersion $Version
        Set-ItemProperty $key DisplayIcon $app
        Set-ItemProperty $key InstallLocation $root
        Set-ItemProperty $key UninstallString ('"' + $app + '" --uninstall')
        return
    }

    if (-not $RemoveMachine) {
        if (-not $Confirmed -and -not (Show-SetupDialog 'NZXT Ctrl deinstallieren und laufende Instanzen beenden?' 'Uninstall NZXT Ctrl and close running instances?')) { return }
        $arguments = '-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File "' + $PSCommandPath + '" -RemoveMachine'
        $child = Start-Process -FilePath $ps -ArgumentList $arguments -Verb RunAs -Wait -PassThru -WorkingDirectory $PSHOME
        if ($child.ExitCode -ne 0) { throw "Deinstallation fehlgeschlagen (ExitCode $($child.ExitCode))." }
        Remove-UserSettings
        return
    }
    Close-InstalledApp
    $service = 'HKLM:\SYSTEM\CurrentControlSet\Services\NZXTCtrlSensors'
    if ((Test-Path $service) -and (Show-SetupDialog 'Sensordienst ebenfalls entfernen?' 'Remove the sensor service too?')) {
        $result = Start-Process -FilePath $app -ArgumentList '--setup-uninstall-sensor-service' -PassThru -Wait -WindowStyle Hidden
        if ($result.ExitCode -ne 0) {
            Show-SetupDialog 'Sensordienst konnte nicht entfernt werden.' 'Sensor service removal failed.' -Warning
        }
    }
    $pawn = Join-Path $env:ProgramFiles 'PawnIO\uninstall.exe'
    if (-not (Test-Path $service) -and (Test-Path -LiteralPath $pawn) -and
        (Show-SetupDialog 'PawnIO entfernen? Andere Programme können diesen Treiber verwenden.' 'Remove PawnIO? Other programs may use this driver.')) {
        try {
            $result = Start-Process -FilePath $pawn -ArgumentList '-uninstall' -Verb RunAs -Wait -PassThru
            if ($result.ExitCode -notin 0,3010) { throw 'PawnIO' }
        } catch {
            Show-SetupDialog 'PawnIO konnte nicht entfernt werden.' 'PawnIO removal failed.' -Warning
        }
    }
    Close-InstalledApp
    [IO.File]::Delete($link)
    foreach ($file in 'NZXT-Ctrl.exe','LICENSE','THIRD-PARTY-NOTICES.md','licenses\pawnio\COPYING','licenses\pawnio\NOTICE.md','close-installed-app.ps1') {
        $installedFile = Join-Path $root $file
        if ([IO.File]::Exists($installedFile)) { [IO.File]::Delete($installedFile) }
    }
    Remove-Item -LiteralPath $key
    [IO.File]::Delete($PSCommandPath)
    foreach ($folder in 'licenses\pawnio','licenses','.') {
        $path = Join-Path $root $folder
        if ([IO.Directory]::Exists($path) -and -not (Get-ChildItem -LiteralPath $path -Force)) { [IO.Directory]::Delete($path) }
    }
} catch {
    Show-SetupDialog "Fehler bei der Einrichtung. $_" "Setup error. $_" -Warning
    exit 1
}
