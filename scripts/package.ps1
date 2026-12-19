param(
    [Parameter(Mandatory = $true)]
    [string]$CoreDirectory,

    [string]$OutputDirectory = (Join-Path $PSScriptRoot '..\dist')
)

$ErrorActionPreference = 'Stop'
$project = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$core = (Resolve-Path -LiteralPath $CoreDirectory).Path
$output = New-Item -ItemType Directory -Path $OutputDirectory -Force
$dist = Join-Path $output.FullName 'JuniperMusic-windows-x64.zip'
$tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$stage = Join-Path $tempRoot ('juniper-release-' + [guid]::NewGuid().ToString('N'))
$release = Join-Path $stage 'Juniper Music'
$bundledCore = Join-Path $release 'native-core'
New-Item -ItemType Directory -Path $bundledCore -Force | Out-Null

Push-Location $project
try {
    & cargo build --release --locked
    if ($LASTEXITCODE) { throw 'Juniper build failed.' }

    $files = @(
        'amcore.exe', 'native', 'libgcc_s_seh-1.dll', 'libstdc++-6.dll',
        'libwinpthread-1.dll', 'licenses', 'LICENSE', 'THIRD_PARTY.md',
        'build-info.json', 'corresponding-source.tar.gz'
    )
    foreach ($file in $files) {
        Copy-Item -LiteralPath (Join-Path $core $file) -Destination $bundledCore -Recurse
    }
    # The official 0.2.0 release supplies the native helper and its runtime; Juniper's own
    # core, built from native-core/, sits next to it as amcore-juniper.exe.
    $releaseVersion = & (Join-Path $core 'amcore.exe') version
    if ($LASTEXITCODE -ne 0 -or $releaseVersion -notmatch '0\.2\.0 / protocol 1') {
        throw 'Native Core 0.2.0 (protocol 1) for Windows x64 is required.'
    }
    Push-Location (Join-Path $project 'native-core')
    try {
        $env:CGO_ENABLED = '1'
        $env:CC = 'gcc'
        $env:CXX = 'g++'
        $env:CGO_LDFLAGS_ALLOW = '.*libxaacdec\.a.*'
        & python scripts/build_aac.py
        if ($LASTEXITCODE) { throw 'The AAC decoder build failed.' }
        & go test -tags amcore_aac ./service ./player ./codec ./stream
        if ($LASTEXITCODE) { throw 'Native Core tests failed.' }
        & go build -tags amcore_aac -trimpath '-ldflags=-s -w' -o (Join-Path $bundledCore 'amcore-juniper.exe') ./cmd/amcore
        if ($LASTEXITCODE) { throw 'Native Core build failed.' }
    }
    finally {
        Pop-Location
    }
    & (Join-Path $bundledCore 'amcore-juniper.exe') version
    if ($LASTEXITCODE) { throw 'The bundled Native Core executable could not run.' }

    $app = Join-Path $release 'Juniper Music.exe'
    Copy-Item -LiteralPath (Join-Path $project 'target\release\juniper-music.exe') -Destination $app
    Copy-Item -LiteralPath (Join-Path $project 'README.md') -Destination $release
    if (Test-Path -LiteralPath (Join-Path $project 'LICENSE')) {
        Copy-Item -LiteralPath (Join-Path $project 'LICENSE') -Destination $release
    }
    Copy-Item -LiteralPath (Join-Path $project 'assets\Inter-OFL.txt') -Destination $release
    Copy-Item -LiteralPath (Join-Path $project 'assets\third-party') -Destination $release -Recurse
    Copy-Item -LiteralPath (Join-Path $project 'patches\anyrender_vello') -Destination (Join-Path $release 'third-party') -Recurse
    # The source of the core as built, next to the upstream corresponding source.
    & git archive --format=zip -o (Join-Path $bundledCore 'juniper-core-source.zip') HEAD native-core
    if ($LASTEXITCODE) { throw 'Could not archive the Native Core source.' }
    Compress-Archive -LiteralPath $release -DestinationPath $dist -Force
    Write-Output $dist
}
finally {
    Pop-Location
    $resolved = (Resolve-Path -LiteralPath $stage).Path
    if ($resolved.StartsWith($tempRoot, [StringComparison]::OrdinalIgnoreCase) -and
        (Split-Path -Leaf $resolved) -like 'juniper-release-*') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
