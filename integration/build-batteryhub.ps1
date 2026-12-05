param(
    [string]$SourceRepository,
    [switch]$Offline
)

$ErrorActionPreference = 'Stop'
$revision = '01cc08f688ba1d47e506390b40caae3fba3f3d45'
$root = Split-Path -Parent $PSScriptRoot
$target = Join-Path $root 'target'
$source = Join-Path $target 'batteryhub-source'
$archive = Join-Path $target 'batteryhub-source.tar'
$patch = Join-Path $PSScriptRoot 'batteryhub.patch'

function Invoke-Checked {
    param([string]$Executable, [string[]]$Arguments)
    & $Executable @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Executable failed (exit code $LASTEXITCODE)."
    }
}

New-Item -ItemType Directory -Force $source | Out-Null
if (-not $SourceRepository) {
    $SourceRepository = Join-Path $target 'batteryhub-upstream'
    if (-not (Test-Path -LiteralPath $SourceRepository)) {
        if ($Offline) { throw 'Use -SourceRepository to select a local BatteryHub clone.' }
        Invoke-Checked git @(
            'clone', '--depth', '1', '--branch', 'v2.6',
            'https://github.com/ferloom/Wireless-Device-Battery-Monitor.git', $SourceRepository
        )
    }
}
$repository = (Resolve-Path -LiteralPath $SourceRepository).Path.Replace('\', '/')
Invoke-Checked git @('-c', "safe.directory=$repository", '-C', $repository, 'archive', '-o', $archive, $revision)
Invoke-Checked tar @('-xf', $archive, '-C', $source)

# Apply the companion changes to the archive, outside the NZXT Ctrl Git worktree.
$previousCeiling = $env:GIT_CEILING_DIRECTORIES
try {
    $env:GIT_CEILING_DIRECTORIES = $target
    Invoke-Checked git @('-C', $source, 'apply', '--no-index', $patch)
} finally {
    $env:GIT_CEILING_DIRECTORIES = $previousCeiling
}

Push-Location $source
try {
    $build = @('build', '--locked', '--release', '--bin', 'batteryhub-taskbar')
    if ($Offline) { $build += '--offline' }
    Invoke-Checked cargo $build
} finally {
    Pop-Location
}

$exe = Join-Path $source 'target/release/batteryhub-taskbar.exe'
foreach ($profile in @('debug', 'release')) {
    $destination = Join-Path $target $profile
    New-Item -ItemType Directory -Force $destination | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $destination 'batteryhub-nzxt.exe')
    Copy-Item -LiteralPath (Join-Path $source 'LICENSE') -Destination (Join-Path $destination 'BatteryHub-LICENSE.txt')
}
