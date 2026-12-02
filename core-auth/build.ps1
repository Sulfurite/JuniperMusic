param(
    [Parameter(Mandatory = $true)]
    [string]$CoreDirectory
)

$ErrorActionPreference = 'Stop'
$core = (Resolve-Path -LiteralPath $CoreDirectory).Path
$sourceArchive = Join-Path $core 'corresponding-source.tar.gz'
if (!(Test-Path -LiteralPath (Join-Path $core 'amcore.exe')) -or !(Test-Path -LiteralPath $sourceArchive)) {
    throw 'Укажите распакованную папку официального релиза Native Core 0.2.0 для Windows x64.'
}
$sourceVersion = & (Join-Path $core 'amcore.exe') version
if ($LASTEXITCODE -ne 0 -or $sourceVersion -notmatch '0\.2\.0 / protocol 1') {
    throw 'Поддерживается Native Core 0.2.0 с протоколом 1.'
}

$tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$work = Join-Path $tempRoot ('juniper-core-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$overlay = $PSScriptRoot
Push-Location $work
try {
    & tar.exe -xf $sourceArchive --exclude=dependency-sources
    if ($LASTEXITCODE) { throw 'Не удалось распаковать исходники Native Core.' }
    Set-Location -LiteralPath (Join-Path $work 'apple-music-native-core')
    & git apply --whitespace=error-all (Join-Path $overlay 'service.patch') (Join-Path $overlay 'player.patch')
    if ($LASTEXITCODE) { throw 'Патч применим только к исходникам Native Core 0.2.0.' }
    Copy-Item -LiteralPath (Join-Path $overlay 'embedded_prompt.go'), (Join-Path $overlay 'embedded_prompt_test.go') -Destination service
    Copy-Item -LiteralPath (Join-Path $overlay 'native_startup_test.go') -Destination player

    $env:CGO_ENABLED = '1'
    $env:CC = 'gcc'
    $env:CXX = 'g++'
    $env:CGO_LDFLAGS_ALLOW = '.*libxaacdec\.a.*'
    & python scripts/build_aac.py
    if ($LASTEXITCODE) { throw 'Не удалось собрать зависимость AAC.' }
    & go test -tags amcore_aac ./service ./player ./codec
    if ($LASTEXITCODE) { throw 'Тесты ядра завершились ошибкой.' }
    & go build -tags amcore_aac -trimpath '-ldflags=-s -w' -o amcore-juniper.exe ./cmd/amcore
    if ($LASTEXITCODE) { throw 'Не удалось собрать ядро.' }
    Copy-Item -LiteralPath 'amcore-juniper.exe' -Destination $core
    Write-Output (Join-Path $core 'amcore-juniper.exe')
}
finally {
    Pop-Location
    $resolved = (Resolve-Path -LiteralPath $work).Path
    if ($resolved.StartsWith($tempRoot, [StringComparison]::OrdinalIgnoreCase) -and (Split-Path -Leaf $resolved) -like 'juniper-core-*') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
