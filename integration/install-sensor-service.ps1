param([switch]$Uninstall, [string]$SourceExe)

$ErrorActionPreference = 'Stop'
$name = 'NZXTCtrlSensors'
$source = if ($SourceExe) { $SourceExe } elseif (-not $Uninstall) {
    Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release\NZXT-Ctrl.exe'
}
if (-not $Uninstall -and -not (Test-Path -LiteralPath $source -PathType Leaf)) {
    throw 'Build NZXT Ctrl first with cargo build --release --locked.'
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    if ($SourceExe) { throw 'Installing a supplied executable requires elevation.' }
    $argsText = '-NoProfile -ExecutionPolicy Bypass -File "' + $PSCommandPath + '"'
    if ($Uninstall) { $argsText += ' -Uninstall' }
    $child = Start-Process -FilePath "$PSHOME\powershell.exe" -ArgumentList $argsText -Verb RunAs -WindowStyle Hidden -Wait -PassThru
    if ($child.ExitCode -ne 0) { throw "Sensor service setup failed (exit code $($child.ExitCode))." }
    if ($Uninstall) { Write-Output 'NZXT Ctrl Sensor Service removed.' }
    else { Write-Output 'NZXT Ctrl Sensor Service is installed and running.' }
    return
}

$directory = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'NZXT Ctrl Sensors'
$exe = Join-Path $directory 'NZXT-Ctrl.exe'
$command = '"' + $exe + '" --sensor-service'
$service = Get-Service -Name $name -ErrorAction SilentlyContinue
if ($service) {
    $registered = Get-ItemPropertyValue -LiteralPath "HKLM:\SYSTEM\CurrentControlSet\Services\$name" -Name ImagePath
    if ($registered -ne $command) { throw "An unrelated service uses the name $name." }
}

if (Test-Path -LiteralPath $directory) {
    $item = Get-Item -LiteralPath $directory -Force
    if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Unexpected installation directory: $directory"
    }
}

if ($Uninstall) {
    if ($service) {
        Stop-Service -InputObject $service
        $service.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(15))
        & "$env:SystemRoot\System32\sc.exe" delete $name
        if ($LASTEXITCODE -ne 0) { throw "Could not remove $name." }
    }
    if (Test-Path -LiteralPath $exe -PathType Leaf) { [IO.File]::Delete($exe) }
    if ([IO.Directory]::Exists($directory) -and -not (Get-ChildItem -LiteralPath $directory -Force)) {
        [IO.Directory]::Delete($directory)
    }
    return
}

if (-not (Get-Service -Name 'PawnIO' -ErrorAction SilentlyContinue)) {
    throw 'The signed PawnIO driver must be installed before setting up the sensor service.'
}

$admins = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
$system = [Security.Principal.SecurityIdentifier]::new('S-1-5-18')
$users = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-545')
$acl = [Security.AccessControl.DirectorySecurity]::new()
$acl.SetOwner($admins)
$acl.SetAccessRuleProtection($true, $false)
foreach ($entry in @(@($system, 'FullControl'), @($admins, 'FullControl'), @($users, 'ReadAndExecute'))) {
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
        $entry[0], $entry[1], 'ContainerInherit,ObjectInherit', 'None', 'Allow'
    ))
}
[IO.Directory]::CreateDirectory($directory, $acl) | Out-Null
Set-Acl -LiteralPath $directory -AclObject $acl

$staged = Join-Path $directory ([guid]::NewGuid().ToString() + '.tmp')
try {
    if (-not [string]::Equals($source, $exe, [StringComparison]::OrdinalIgnoreCase)) {
        [IO.File]::Copy($source, $staged)
        $fileAcl = Get-Acl -LiteralPath $staged
        $fileAcl.SetOwner($admins)
        Set-Acl -LiteralPath $staged -AclObject $fileAcl
    }
    if ($service) {
        Stop-Service -InputObject $service
        $service.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(15))
    }
    if ([IO.File]::Exists($staged)) {
        if ([IO.File]::Exists($exe)) { [IO.File]::Delete($exe) }
        [IO.File]::Move($staged, $exe)
    }
    if (-not $service) {
        New-Service -Name $name -DisplayName 'NZXT Ctrl Sensor Service' -BinaryPathName $command -StartupType Automatic -DependsOn 'PawnIO' | Out-Null
    } else {
        Set-Service -Name $name -StartupType Automatic
    }
    Start-Service -Name $name
    (Get-Service -Name $name).WaitForStatus('Running', [TimeSpan]::FromSeconds(15))
} finally {
    if ([IO.File]::Exists($staged)) { [IO.File]::Delete($staged) }
}
