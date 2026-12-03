param(
    [Parameter(Mandatory = $true)]
    [string]$CoreDirectory,

    [string]$OutputDirectory = (Join-Path $PSScriptRoot '..\dist'),

    [ValidateSet('legacy-ui', 'dioxus-ui', 'blitz-ui')]
    [string]$Ui = 'dioxus-ui',

    [switch]$YouTubeVideo
)

$ErrorActionPreference = 'Stop'
if ($YouTubeVideo -and $Ui -eq 'legacy-ui') { throw 'The YouTube player requires a Dioxus interface.' }
$features = if ($YouTubeVideo) { "$Ui,youtube-video" } else { $Ui }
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
    & cargo build --release --locked --no-default-features --features $features
    if ($LASTEXITCODE) { throw 'Juniper build failed.' }

    $files = @(
        'amcore.exe', 'native', 'libgcc_s_seh-1.dll', 'libstdc++-6.dll',
        'libwinpthread-1.dll', 'licenses', 'LICENSE', 'THIRD_PARTY.md',
        'build-info.json', 'corresponding-source.tar.gz'
    )
    foreach ($file in $files) {
        Copy-Item -LiteralPath (Join-Path $core $file) -Destination $bundledCore -Recurse
    }
    & (Join-Path $project 'core-auth\build.ps1') -CoreDirectory $bundledCore
    if (!(Test-Path -LiteralPath (Join-Path $bundledCore 'amcore-juniper.exe'))) {
        throw 'The extended Native Core executable is missing.'
    }
    & (Join-Path $bundledCore 'amcore-juniper.exe') version
    if ($LASTEXITCODE) { throw 'The bundled Native Core executable could not run.' }

    $app = Join-Path $release 'Juniper Music.exe'
    Copy-Item -LiteralPath (Join-Path $project 'target\release\juniper-music.exe') -Destination $app
    Copy-Item -LiteralPath (Join-Path $project 'README.md') -Destination $release
    Copy-Item -LiteralPath (Join-Path $project 'assets\Inter-OFL.txt') -Destination $release
    Copy-Item -LiteralPath (Join-Path $project 'assets\third-party') -Destination $release -Recurse
    if ($Ui -eq 'blitz-ui') {
        Copy-Item -LiteralPath (Join-Path $project 'patches\anyrender_vello') -Destination (Join-Path $release 'third-party') -Recurse
    }
    Copy-Item -LiteralPath (Join-Path $project 'core-auth') -Destination $bundledCore -Recurse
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
