#Requires -Version 7.0
# Run a release build with an isolated profile, no CLI and no network checks.
param(
    [string]$Binary = "$PSScriptRoot/../target/release/deckiyo.exe",
    [ValidateRange(3, 100)][int]$Runs = 10,
    [string]$Scratch = [IO.Path]::GetTempPath()
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'This benchmark requires Windows.' }
$exe = Get-Item -LiteralPath $Binary
$root = (Resolve-Path -LiteralPath $Scratch).Path
$profileName = 'deckiyo-bench-' + [guid]::NewGuid().ToString('N')
$profilePath = Join-Path $root $profileName
$dir = New-Item -ItemType Directory -Path $profilePath
function Get-SampleMedian([double[]]$Numbers) {
    $sorted = @($Numbers | Sort-Object)
    $a = [Math]::Floor(($sorted.Count - 1) / 2)
    $b = [Math]::Floor($sorted.Count / 2)
    return [Math]::Round(($sorted[$a] + $sorted[$b]) / 2, 2)
}
try {
    $cfg = New-Item -ItemType Directory -Path (Join-Path $dir.FullName '.pilot-deck')
    $launch = [Diagnostics.ProcessStartInfo]::new($exe.FullName)
    $launch.WorkingDirectory = $dir.FullName
    $launch.UseShellExecute = $false
    $launch.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    # Start with no inherited provider endpoints, credentials or agent home overrides.
    $launch.Environment.Clear()
    foreach ($name in 'SystemRoot', 'WINDIR', 'COMSPEC', 'SystemDrive', 'PATHEXT', 'ProgramData', 'ProgramFiles') {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($value) { $launch.Environment[$name] = $value }
    }
    foreach ($name in 'USERPROFILE', 'HOME', 'LOCALAPPDATA', 'APPDATA', 'TEMP', 'TMP', 'CODEWHALE_HOME') {
        $launch.Environment[$name] = $dir.FullName
    }
    $launch.Environment['PATH'] = "$env:SystemRoot\System32"
    $samples = foreach ($i in 0..$Runs) {
        Set-Content -LiteralPath (Join-Path $cfg.FullName 'config.json') -Value '{"auto_check":false,"auto_install":false,"runtime_autostart":false,"close_action":"Exit"}'
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $app = [Diagnostics.Process]::Start($launch)
        try {
            do {
                $app.Refresh()
                if ($app.HasExited -or $timer.Elapsed.TotalSeconds -gt 12) { throw 'Window did not open' }
                if ($app.MainWindowHandle -ne 0 -and $app.MainWindowTitle -eq 'Deckiyo') { break }
                [Threading.Thread]::Sleep(2)
            } while ($true)
            $elapsed = $timer.Elapsed.TotalMilliseconds
            if (!(Test-Path -LiteralPath (Join-Path $cfg.FullName 'instance.lock'))) { throw 'Profile not isolated' }
            Start-Sleep -Seconds 2
            $app.Refresh()
            $startCpu = $app.TotalProcessorTime.TotalMilliseconds
            $timer.Restart()
            Start-Sleep -Seconds 3
            $app.Refresh()
            $cpu = 100 * ($app.TotalProcessorTime.TotalMilliseconds - $startCpu) / $timer.Elapsed.TotalMilliseconds / [Environment]::ProcessorCount
            if ($i -gt 0) {
                [pscustomobject]@{
                    WindowMs = [Math]::Round($elapsed, 2)
                    WorkingSetMiB = [Math]::Round($app.WorkingSet64 / 1MB, 2)
                    IdleCpuPercent = [Math]::Round($cpu, 3)
                }
            }
        } finally {
            if (!$app.HasExited) {
                $null = $app.CloseMainWindow()
                if (!$app.WaitForExit(5000)) { $app.Kill(); $app.WaitForExit() }
            }
            $app.Dispose()
        }
    }
    $samples | Format-Table
    [pscustomobject]@{
        Version = $exe.VersionInfo.ProductVersion
        ExecutableMiB = [Math]::Round($exe.Length / 1MB, 2)
        Runs = $Runs
        MedianWindowMs = Get-SampleMedian $samples.WindowMs
        MedianWorkingSetMiB = Get-SampleMedian $samples.WorkingSetMiB
        MedianIdleCpuPercent = Get-SampleMedian $samples.IdleCpuPercent
    } | Format-List
} finally {
    if ($dir.Parent.FullName -eq $root.TrimEnd('\') -and $dir.Name -eq $profileName) {
        Remove-Item -LiteralPath $dir.FullName -Recurse -Force
    }
}
