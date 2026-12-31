#requires -Version 7.2
[CmdletBinding()]
param(
    [ValidateSet('Quick','Full','Stress','Soak')] [string]$Mode = 'Quick',
    [ValidateRange(1,2147483647)] [long]$Seed = 1001,
    [ValidateRange(1,1000000)] [int]$Steps = 20000,
    [ValidateRange(1,1000)] [int]$Runs = 20,
    [ValidateRange(1,1000)] [int]$Cycles = 100,
    [ValidateRange(1,86400)] [int]$DurationSeconds = 7200,
    [string]$Ffmpeg,
    [string]$ResultsDirectory = (Join-Path $PSScriptRoot '..\target\qa'),
    [switch]$SelfTest
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\qa-process.ps1"
$root = (Resolve-Path "$PSScriptRoot\..").Path
$base = [IO.Path]::GetFullPath($ResultsDirectory, $PWD.Path)
$id = [guid]::NewGuid().ToString('N')
$run = (New-Item -ItemType Directory -Path (Join-Path $base "$Mode-$id")).FullName
$work = (New-Item -ItemType Directory -Path (Join-Path $run "scratch-$id")).FullName
$results = [Collections.Generic.List[object]]::new()
$pass = 'test result: ok\. [1-9]\d* passed'
$one = 'test result: ok\. 1 passed;'
$goPass = '(?m)^--- PASS:'
$testArgs = @('--ignored','--nocapture','--test-threads=1')
Write-Host $run
$old = @{}
$envNames = @('TEMP','TMP','JUNIPER_APP_DATA','JUNIPER_QA_CORE','JUNIPER_STRESS_STEPS',
    'JUNIPER_STRESS_SEED','JUNIPER_QA_SECONDS','JUNIPER_QA_CRASH','JUNIPER_SNAPSHOTS',
    'JUNIPER_UPDATE_LOOP_PREVIEW','JUNIPER_PREVIEW_DIR','JUNIPER_TEST_MIXES','JUNIPER_QA_CACHE_ONLY',
    'JUNIPER_TEST_ROLE','JUNIPER_TEST_INSTANCE','JUNIPER_TEST_INTERRUPTED_WRITE','QA_OUT','QA_VARIANTS','TOUR_SIZES',
    'AMCORE_TEST_ACCOUNT_WINDOW','AMCORE_MOCK_HELPER','AMCORE_MOCK_RUNTIME','RUST_BACKTRACE',
    'RUST_TEST_THREADS','CARGO_BUILD_JOBS','GOMAXPROCS','PATH','CGO_ENABLED','CGO_LDFLAGS_ALLOW',
    'PYTHON3','CGO_CFLAGS')
foreach ($key in $envNames) { $old[$key] = [Environment]::GetEnvironmentVariable($key) }

function Invoke-JuniperLifecycle([int]$Count) {
    for ($i=1; $i -le $Count; $i++) {
        $env:JUNIPER_QA_CRASH = if ($i % 10 -eq 0) { '1' } else { $null }
        Invoke-JuniperCheck "cycle$i" $bin (@('qa_lifecycle') + $testArgs) 30 $one
        $ids = Select-String -LiteralPath "$run\cycle$i.err" -Pattern '^core_pid=(\d+)'
        if (@($ids).Count -ne (1 + [int]($i % 10 -eq 0))) { throw "cycle$i missing daemon" }
        foreach ($line in $ids) {
            $child = Get-Process -Id $line.Matches[0].Groups[1].Value -ErrorAction SilentlyContinue
            if ($child -and $child.Path -eq $env:JUNIPER_QA_CORE) { throw "cycle$i leaked its daemon" }
        }
    }
}

Push-Location $root
try {
    foreach ($key in $envNames) {
        # A null string argument to .NET can become an empty, still present variable.
        if ($key -match '^(JUNIPER_|AMCORE_|QA_|TOUR_)') { Remove-Item -LiteralPath "Env:$key" -ErrorAction SilentlyContinue }
    }
    $env:TEMP = $env:TMP = $work
    $env:JUNIPER_APP_DATA = (New-Item -ItemType Directory "$work\Профиль").FullName
    $env:QA_OUT = $env:JUNIPER_SNAPSHOTS = (New-Item -ItemType Directory "$run\images").FullName
    $env:JUNIPER_PREVIEW_DIR = (New-Item -ItemType Directory "$run\previews").FullName
    $env:JUNIPER_QA_CACHE_ONLY = '1'
    $env:RUST_BACKTRACE='1'
    $env:RUST_TEST_THREADS='4'
    $env:CARGO_BUILD_JOBS='6'
    $env:GOMAXPROCS='4'
    if ($SelfTest) {
        if (Test-Path Env:JUNIPER_UPDATE_LOOP_PREVIEW) { throw 'Preview generation must be opt-in' }
        $shell = (Get-Process -Id $PID).Path
        foreach ($case in 'exit','empty','timeout') {
            $cmd = @{exit='exit 9';empty='Write-Output 0';timeout='Start-Sleep -Seconds 30'}[$case]
            $expected = @{exit='exit 9';empty='missing test or completion marker';timeout='timeout'}[$case]
            try {
                Invoke-JuniperCheck $case $shell @('-NoProfile','-Command',$cmd) 3 $one
                throw "undetected $case"
            } catch {
                if ($results[-1].reason -ne $expected) { throw }
            }
        }
        Write-Host 'Self-test passed'
        return
    }

    if (!$env:PYTHON3) {
        $env:PYTHON3 = if (Test-Path C:\Python313\python.exe) { 'C:\Python313\python.exe' } else { (Get-Command python).Source }
    }
    if (!(Get-Command gcc -ErrorAction SilentlyContinue)) {
        foreach ($dir in 'C:\msys64\ucrt64\bin','C:\Strawberry\c\bin') {
            if (Test-Path "$dir\gcc.exe") { $env:PATH = "$dir;$env:PATH"; break }
        }
    }
    $env:CGO_ENABLED='1'
    $env:CGO_LDFLAGS_ALLOW='.*libxaacdec\.a.*'
    $env:JUNIPER_QA_CORE="$work\amcore-qa.exe"
    $env:JUNIPER_STRESS_STEPS="$Steps"
    $env:JUNIPER_STRESS_SEED="$Seed"
    $env:JUNIPER_QA_SECONDS="$DurationSeconds"
    $env:QA_VARIANTS='flat'
    $env:TOUR_SIZES='900x700'
    $full = $Mode -eq 'Full'
    $normal = $full -or $Mode -eq 'Quick'
    Push-Location native-core
    try {
        if ($normal) {
            Invoke-JuniperCheck vet go @('vet','./...')
            Invoke-JuniperCheck go-tests go @('test','-count=1','-v','-timeout=180s','./...') 600 $goPass
            if ($full) {
                Invoke-JuniperCheck race go @('test','-race','-shuffle=on','-count=5','-v','-timeout=240s','./...') 900 $goPass
                if (Test-Path 'build/aac/libxaacdec.a') {
                    $aac = (Get-Content 'build/aac/build-id' -Raw).Trim()
                    if ($aac -notmatch '^[a-f0-9]{64}$') { throw 'Invalid AAC build id' }
                    $env:CGO_CFLAGS = '-O2 -g -DAMCORE_AAC_BUILD_ID=0x' + $aac.Substring(0,16)
                    Invoke-JuniperCheck aac go @('test','-tags','amcore_aac','-count=1','-v','-timeout=180s','./...') 600 $goPass
                } else { Write-Warning 'AAC not built. Skipping tagged suite.' }
            }
        }
        Invoke-JuniperCheck core go @('build','-o',$env:JUNIPER_QA_CORE,'./cmd/amcore')
    } finally { Pop-Location }

    if ($normal) {
        Invoke-JuniperCheck clippy cargo @('clippy','--all-targets','--locked','--','-D','warnings') 1800
        foreach ($plugin in 'lastfm','listenbrainz') {
            Invoke-JuniperCheck $plugin cargo @('test','--locked','--manifest-path',"assets/plugins/$plugin/logic/Cargo.toml") 900 $pass
        }
        if ($full) {
            Invoke-JuniperCheck debug cargo @('test','--locked') 2400 $pass
            Invoke-JuniperCheck release cargo @('build','--release','--locked') 2400
        }
    }
    # The test runner is a GUI-subsystem executable in release mode. Always
    # wait for the real process and collect both streams, even outside cargo.
    Invoke-JuniperCheck compile cargo @('test','--release','--locked','--no-run','--message-format=json') 2400
    $artifact = Get-Content -LiteralPath "$run\compile.out" | ForEach-Object {
        if ($_ -match '"executable":') { $_ | ConvertFrom-Json -AsHashtable }
    } | Where-Object { $_.executable -and $_.profile.test -and $_.target.name -eq 'juniper-music' }
    if (@($artifact).Count -ne 1) { throw 'Expected one Juniper test executable' }
    $bin = Join-Path $work 'desktop-tests.exe'
    Copy-Item -LiteralPath $artifact.executable -Destination $bin
    if ($normal) {
        Invoke-JuniperCheck release-tests $bin @('--test-threads=4') 900 $pass
        Invoke-JuniperLifecycle $(if ($full) { $Cycles } else { 1 })
        if ($Ffmpeg) {
            # The cache uses the hash of a canonical manifest URL. The test binary
            # must fail on a cache miss, without attempting to contact that URL.
            $cache = (New-Item -ItemType Directory "$env:JUNIPER_APP_DATA\motion-artwork" -Force).FullName
            $urls = foreach ($i in 1..5) {
                $url = "https://mvod.itunes.apple.com/juniper-qa/$i.m3u8"
                $hash = [Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($url))
                $file = Join-Path $cache "$([Convert]::ToHexString($hash).ToLowerInvariant()).mp4"
                Invoke-JuniperCheck "clip$i" $Ffmpeg @('-nostdin','-v','error','-f','lavfi','-i',
                    "testsrc2=size=320x320:rate=30:duration=3,hue=h=$($i*50)",'-an','-threads','2',
                    '-c:v','libx264','-pix_fmt','yuv420p','-movflags','+faststart',$file) 60
                $url
            }
            $env:JUNIPER_TEST_MIXES = $urls -join "`n"
            foreach ($filter in 'live_motion_mix','motion_visibility_frames','motion_window_fixture') {
                Invoke-JuniperCheck $filter $bin (@($filter) + $testArgs) 60 $one
            }
        }
    }
    if ($full) {
        foreach ($filter in 'tour_snapshots','qa_matrix_snapshots','marketplace_snapshots','marketplace_previews','stage_snapshots',
            'lyric_pixels_follow_the_playback_clock','perf_cover_writes','scroll_frame_cost') {
            Invoke-JuniperCheck $filter $bin (@($filter) + $testArgs) 300 $one
        }
    }
    if ($full -or $Mode -eq 'Stress') {
        foreach ($filter in 'perf_baseline','perf_lyrics','qa_library_scale') {
            Invoke-JuniperCheck $filter $bin (@($filter) + $testArgs) 300 $one
        }
        for ($i=0; $i -lt $Runs; $i++) {
            $n=$Seed+$i
            $env:JUNIPER_STRESS_SEED="$n"
            Invoke-JuniperCheck "seed$n" $bin (@('long_random_clicks') + $testArgs) (120+[int]($Steps/50)) "complete seed=$n clicks=$Steps "
        }
    }
    if ($Mode -eq 'Soak') {
        Invoke-JuniperCheck soak $bin (@('qa_soak') + $testArgs) ($DurationSeconds+120) 'completed ticks=' 40
    }
} finally {
    Pop-Location
    foreach ($key in $envNames) {
        if ($null -eq $old[$key]) { Remove-Item -LiteralPath "Env:$key" -ErrorAction SilentlyContinue }
        else { [Environment]::SetEnvironmentVariable($key,$old[$key]) }
    }
    $resolved = (Resolve-Path -LiteralPath $work).Path
    if ($resolved -eq (Join-Path $run "scratch-$id") -and !(Get-Item -LiteralPath $work).LinkType) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
