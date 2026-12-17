$ErrorActionPreference = 'Stop'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    cargo.exe run --release --example build-setup
    if ($LASTEXITCODE -ne 0) { throw 'Setup build failed.' }
} finally {
    Pop-Location
}
