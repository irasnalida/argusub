# Runs one render benchmark scenario and writes a JSON report.
#
#   .\scripts\bench.ps1 -Video bench\fixtures\sample.mp4 -Scenario playback -Frames 200
#
# Reports go to bench\runs and are ignored by Git. After each run the static
# dashboard's data file (bench\data.js) is regenerated. Open bench\index.html
# in a browser to view the results.

param(
    [Parameter(Position = 0)]
    [string] $Video = "",

    [ValidateSet("", "idle", "notify", "playhead", "hover", "edit", "playback")]
    [string] $Scenario = "",

    [int] $Frames = 240,
    [int] $Warmup = 10,
    [int] $SettleMs = 1000,
    [int] $TimeoutMs = 120000,
    [string] $Out,
    [string] $Tag,
    [switch] $DebugBuild,
    [switch] $NoReport
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not $Tag) {
        $Tag = Get-Date -Format "yyyyMMdd-HHmmss"
    }
    $resolvedScenario = if ($Scenario) {
        $Scenario
    }
    elseif ($Video -and $Video -notmatch '\.(ass|ssa|srt)$') {
        "playback"
    }
    else {
        "notify"
    }
    if (-not $Out) {
        $Out = Join-Path "bench\runs" "$Tag-$resolvedScenario.json"
    }

    $arguments = @("run")
    if (-not $DebugBuild) {
        $arguments += "--release"
    }
    $arguments += @(
        "--features", "bench",
        "--"
    )
    if ($Scenario) {
        $arguments += @("--bench-scenario", $Scenario)
    }
    $arguments += @(
        "--bench-frames", "$Frames",
        "--bench-warmup", "$Warmup",
        "--bench-settle-ms", "$SettleMs",
        "--bench-timeout-ms", "$TimeoutMs",
        "--bench-out", $Out
    )
    if ($Video) {
        $arguments += $Video
    }

    & cargo @arguments
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }

    Write-Host "bench: report written to $Out"
    if (-not $NoReport) {
        & (Join-Path $PSScriptRoot "bench-report.ps1")
    }
}
finally {
    Pop-Location
}
