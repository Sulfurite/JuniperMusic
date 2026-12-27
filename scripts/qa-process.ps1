# Called from qa.ps1 in a fresh run directory. Only stop a process we launched.
function Invoke-JuniperCheck {
    param([string]$Name, [string]$Exe, [string[]]$Arguments,
          [int]$Timeout = 900, [string]$Expect, [int]$Heartbeat = 0)
    $out = Join-Path $run "$Name.out"
    $err = Join-Path $run "$Name.err"
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $reason = ''
    $code = -1
    $peak = 0
    $process = $null
    try {
        # The arguments used here are executable flags, test filters and generated paths.
        $quoted = foreach ($a in $Arguments) {
            if ($a.Contains('"')) { throw 'Unexpected quote in argument' }
            '"' + $a + '"'
        }
        $process = Start-Process -FilePath $Exe -ArgumentList $quoted -PassThru -WindowStyle Hidden -RedirectStandardOutput $out -RedirectStandardError $err
        $nextSample = 0
        $core = $null
        while (!$process.WaitForExit(250)) {
            $process.Refresh()
            $peak = [Math]::Max([long]$peak, $process.PrivateMemorySize64)
            $logs = Get-Item -LiteralPath $out,$err
            $elapsed = $watch.Elapsed.TotalSeconds
            if ($elapsed -gt $Timeout) { $reason = 'timeout' }
            if ($peak -gt 3GB) { $reason = 'private memory > 3 GiB' }
            if (($logs | Measure-Object Length -Sum).Sum -gt 12MB) { $reason = 'log limit' }
            if ($Heartbeat -and ([datetime]::UtcNow - $logs[1].LastWriteTimeUtc).TotalSeconds -gt $Heartbeat) {
                $reason = 'missing heartbeat'
            }
            if ($elapsed -ge $nextSample -or $reason) {
                $nextSample = $elapsed + 5
                if (!$core -and $Heartbeat) {
                    $match = Select-String -LiteralPath $err -Pattern '^core_pid=(\d+)' | Select-Object -Last 1
                    if ($match) { $core = Get-Process -Id $match.Matches[0].Groups[1].Value -ErrorAction SilentlyContinue }
                }
                foreach ($item in @($process, $core)) {
                    if (!$item -or $item.HasExited) { continue }
                    $item.Refresh()
                    [pscustomobject]@{
                        sec = [int]$elapsed
                        pid = $item.Id
                        cpu_s = [math]::Round($item.CPU,3)
                        private = $item.PrivateMemorySize64
                        rss = $item.WorkingSet64
                        threads = $item.Threads.Count
                        handles = $item.HandleCount
                    } | Export-Csv -Append -LiteralPath (Join-Path $run "$Name.csv")
                    if ($item.PrivateMemorySize64 -gt 3GB) { $reason = 'memory limit' }
                }
            }
            if ($reason) {
                Get-Content -LiteralPath $err -Tail 16 | Set-Content (Join-Path $run "$Name.last")
                break
            }
        }
        if (!$reason) {
            $process.WaitForExit()
            $code = $process.ExitCode
        }
    } catch { $reason = $_.Exception.Message }
    finally {
        if ($process) {
            if (!$process.HasExited) { $process.Kill($true); $null = $process.WaitForExit(5000) }
            $process.Dispose()
        }
        if ($core) { $core.Dispose() }
    }
    $output = (Get-Content -Raw -LiteralPath $out -ErrorAction SilentlyContinue) + "`n" + (Get-Content -Raw -LiteralPath $err -ErrorAction SilentlyContinue)
    if (!$reason -and $code -ne 0) { $reason = "exit $code" }
    if (!$reason -and $Expect -and $output -notmatch $Expect) { $reason = 'missing test or completion marker' }
    $counts = @{passed=0;failed=0;ignored=0}
    foreach ($m in [regex]::Matches($output,'test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored')) {
        $counts.passed += [int]$m.Groups[1].Value
        $counts.failed += [int]$m.Groups[2].Value
        $counts.ignored += [int]$m.Groups[3].Value
    }
    foreach ($m in [regex]::Matches($output,'(?m)^--- (PASS|FAIL|SKIP):')) {
        $counts[@{PASS='passed';FAIL='failed';SKIP='ignored'}[$m.Groups[1].Value]]++
    }
    $results.Add([pscustomobject]@{
        name=$Name; arguments=$Arguments; exit=$code; seconds=[math]::Round($watch.Elapsed.TotalSeconds,3)
        peakPrivate=$peak; reason=$reason; tests=$counts
    })
    ConvertTo-Json -InputObject $results -Depth 6 | Set-Content -LiteralPath (Join-Path $run 'summary.json')
    Write-Host "$Name $code $reason ($($results[-1].seconds) s)"
    if ($reason) { throw "$Name failed. $reason" }
}
