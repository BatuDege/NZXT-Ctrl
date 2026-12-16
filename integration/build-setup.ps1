param([string]$InnoSetupCompiler)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

if (-not $InnoSetupCompiler) {
    $InnoSetupCompiler = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
    if (-not $InnoSetupCompiler) {
        $InnoSetupCompiler = @(
            "$root\target\inno-setup\ISCC.exe"
            "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
        ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    }
}
if (-not $InnoSetupCompiler) {
    throw 'Install Inno Setup 6 or pass the path to ISCC.exe with -InnoSetupCompiler.'
}
$InnoSetupCompiler = (Resolve-Path -LiteralPath $InnoSetupCompiler).Path

$cargo = (Get-Command cargo.exe -ErrorAction SilentlyContinue).Source
if (-not $cargo) {
    $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
}

Push-Location -LiteralPath $root
try {
    $metadata = & $cargo metadata --format-version 1 --no-deps --locked
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    $packages = ($metadata | ConvertFrom-Json).packages
    $version = ($packages | Where-Object name -eq 'NZXT-Ctrl').version
    if (-not $version) { throw 'Could not determine the NZXT-Ctrl version.' }

    & $cargo build --release --locked --target x86_64-pc-windows-msvc --target-dir (Join-Path $root 'target')
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }

    & $InnoSetupCompiler "/DAppVersion=$version" (Join-Path $PSScriptRoot 'setup.iss')
    if ($LASTEXITCODE -ne 0) { throw 'Setup build failed.' }
}
finally {
    Pop-Location
}
