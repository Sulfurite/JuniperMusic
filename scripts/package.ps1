param(
    # Optional offline copy of the official 0.2.0 bundle (or a previous full Juniper ZIP).
    [string]$CoreDirectory,

    [string]$OutputDirectory = (Join-Path $PSScriptRoot '..\dist')
)

$ErrorActionPreference = 'Stop'
$python = if ($env:PYTHON3) { $env:PYTHON3 } else { 'python' }
$project = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$core = if ($CoreDirectory) { (Resolve-Path -LiteralPath $CoreDirectory).Path }
$output = New-Item -ItemType Directory -Path $OutputDirectory -Force
$dist = Join-Path $output.FullName 'JuniperMusic-windows-x64.zip'
$tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$stage = Join-Path $tempRoot ('juniper-release-' + [guid]::NewGuid().ToString('N'))
$release = Join-Path $stage 'Juniper Music'
$bundledCore = Join-Path $release 'native-core'
New-Item -ItemType Directory -Path $bundledCore -Force | Out-Null

function Assert-JuniperFileHash([string]$Path, [string]$Expected) {
    if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Expected) {
        throw "SHA-256 mismatch for $Path"
    }
}

function Copy-JuniperRuntime([string]$Source, [string]$Destination) {
    # The hash of build-info.json inside the pinned upstream ZIP. Even for a local
    # directory, copy only listed files and verify every copy before using any DLL.
    $manifest = Join-Path $Destination 'build-info.json'
    Copy-Item -LiteralPath (Join-Path $Source 'build-info.json') -Destination $manifest
    Assert-JuniperFileHash $manifest 'd4ab9a4fb2416833a449d40e01d399c4f18bebbee68bd208973bf5a2f1aaf90d'
    $metadata = Get-Content -LiteralPath $manifest -Raw | ConvertFrom-Json
    foreach ($entry in $metadata.sha256.PSObject.Properties) {
        if ($entry.Name -eq 'amcore-demo.exe') { continue }
        $target = Join-Path $Destination $entry.Name
        New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force | Out-Null
        Copy-Item -LiteralPath (Join-Path $Source $entry.Name) -Destination $target
        Assert-JuniperFileHash $target $entry.Value
    }
}

function Write-JuniperCoreSource([string]$Destination) {
    # Use Git for the source inventory only. Read bytes from the working tree,
    # including new source files. Never recursively zip runtime data or the AAC build.
    @'
from pathlib import Path
import subprocess, sys, zipfile

root = Path("native-core").resolve()
def paths(*args):
    data = subprocess.check_output(["git", *args, "-z", "--", "native-core"])
    return {Path(p.decode("utf-8")) for p in data.split(b"\0") if p}

known = paths("ls-tree", "-r", "--name-only", "HEAD")
sources = {".go", ".c", ".cpp", ".h", ".s", ".inc", ".py", ".swift", ".mjs", ".sh", ".mk"}
added = {p for p in paths("ls-files", "--cached", "--others", "--exclude-standard")
         if p.suffix.lower() in sources}
blocked = {"build", "bin", "runtime", "reports", "data", "session", "check-data", "cache", "__pycache__", ".git"}
with zipfile.ZipFile(sys.argv[1], "x", zipfile.ZIP_DEFLATED) as archive:
    for path in sorted(known | added):
        if any(s.lower() in blocked or s.lower().endswith("-session") for s in path.parts):
            continue
        if not path.is_file():
            continue
        if path.is_symlink() or not path.resolve().is_relative_to(root):
            raise ValueError(f"Unexpected source link: {path}")
        archive.write(path, path.as_posix())
'@ | & $python -I - $Destination
    if ($LASTEXITCODE) { throw 'Could not archive the Native Core source.' }
}

Push-Location $project
try {
    if (-not $core) {
        # Same upstream ZIP and SHA-256 as src/release.rs. Do not execute a
        # supplier-provided EXE to identify a release.
        $archive = Join-Path $stage 'amcore.zip'
        $url = 'https://github.com/InkCitrus/apple-music-native-core/releases/download/v0.2.0/amcore-0.2.0-windows-amd64.zip'
        Invoke-WebRequest -Uri $url -OutFile $archive -UseBasicParsing -TimeoutSec 300
        Assert-JuniperFileHash $archive 'aeb540d2b98093cb967b8285249c16448f67a3978d263bb5c84b2830a494f8ab'
        Expand-Archive -LiteralPath $archive -DestinationPath (Join-Path $stage 'upstream')
        $core = Join-Path $stage 'upstream\apple-music-native-core'
    }
    Copy-JuniperRuntime $core $bundledCore

    & cargo build --release --locked
    if ($LASTEXITCODE) { throw 'Juniper build failed.' }
    Push-Location (Join-Path $project 'native-core')
    try {
        $env:CGO_ENABLED = '1'
        $env:CC = 'gcc'
        $env:CXX = 'g++'
        $env:CGO_LDFLAGS_ALLOW = '.*libxaacdec\.a.*'
        & $python scripts/build_aac.py
        if ($LASTEXITCODE) { throw 'The AAC decoder build failed.' }
        # cgo's build cache otherwise misses changes to external static libraries.
        $aac = (Get-Content -LiteralPath 'build/aac/build-id' -Raw).Trim()
        if ($aac -notmatch '^[a-f0-9]{64}$') { throw 'Invalid AAC decoder build ID.' }
        $env:CGO_CFLAGS = '-O2 -g -DAMCORE_AAC_BUILD_ID=0x' + $aac.Substring(0, 16)
        & go test -tags amcore_aac ./service ./player ./codec ./stream ./catalog ./automix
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
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $project 'target' }
    Copy-Item -LiteralPath (Join-Path $target 'release\juniper-music.exe') -Destination $app
    Copy-Item -LiteralPath (Join-Path $project 'README.md') -Destination $release
    Copy-Item -LiteralPath (Join-Path $project 'CHANGELOG.md') -Destination $release
    if (Test-Path -LiteralPath (Join-Path $project 'LICENSE')) {
        Copy-Item -LiteralPath (Join-Path $project 'LICENSE') -Destination $release
    }
    Copy-Item -LiteralPath (Join-Path $project 'assets\Inter-OFL.txt') -Destination $release
    Copy-Item -LiteralPath (Join-Path $project 'assets\third-party') -Destination $release -Recurse
    Copy-Item -LiteralPath (Join-Path $project 'patches\anyrender_vello') -Destination (Join-Path $release 'third-party') -Recurse
    # The source of the core as built, next to the upstream corresponding source.
    Write-JuniperCoreSource (Join-Path $bundledCore 'juniper-core-source.zip')
    Compress-Archive -LiteralPath $release -DestinationPath $dist -Force
    $hash = (Get-FileHash -LiteralPath $dist -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $(Split-Path -Leaf $dist)" | Set-Content -LiteralPath "$dist.sha256" -Encoding ascii
    Write-Output $dist
    Write-Output "$dist.sha256"
}
finally {
    Pop-Location
    $resolved = (Resolve-Path -LiteralPath $stage).Path
    if ($resolved.StartsWith($tempRoot, [StringComparison]::OrdinalIgnoreCase) -and
        (Split-Path -Leaf $resolved) -like 'juniper-release-*') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
