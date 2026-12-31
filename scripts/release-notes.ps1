# Render the release section for this tag, with the checksum of the uploaded Windows archive.
param(
    [Parameter(Mandatory)][ValidatePattern('^v\d+\.\d+\.\d+$')][string]$Tag,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$Sha256
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$version = $Tag.Substring(1)
$log = Get-Content -Raw -Encoding utf8 -LiteralPath (Join-Path $root 'CHANGELOG.md')
$section = [regex]::Match($log, '(?ms)^## \[' + [regex]::Escape($version) + '\][^\n]*\n(.*?)(?=^## |^\[Unreleased\]:|\z)')
if (-not $section.Success -or -not $section.Groups[1].Value.Trim()) {
    throw "No release notes for $Tag in CHANGELOG.md"
}
$changes = $section.Groups[1].Value.Trim()
@"
Juniper Music $version for Windows 11 x64.

**Download ``JuniperMusic-windows-x64.zip``** for the player, Native Core, licences and third-party sources. Exit Juniper from the tray, unpack the entire ``Juniper Music`` folder and run ``Juniper Music.exe``.

## What's new

$changes

The full history is in [CHANGELOG.md](https://github.com/Sulfurite/JuniperMusic/blob/$Tag/CHANGELOG.md).

## Checks

The Rust test suite and the AAC-enabled Native Core service, player, codec, stream, catalog and automix tests passed during packaging.

## Assets

| File | SHA-256 |
|---|---|
| ``JuniperMusic-windows-x64.zip`` | ``$Sha256`` |
| ``JuniperMusic-windows-x64.zip.sha256`` | The same hash in ``sha256sum`` format |
"@
