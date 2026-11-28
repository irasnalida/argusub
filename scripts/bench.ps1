# Runs one render benchmark scenario and writes a JSON report.
#
#   .\scripts\bench.ps1 -Video D:\clips\episode.mkv -Scenario playback -Frames 240
#
# The app must be built with the `bench` feature, which also enables GPUI
# Fast's `Window::layout_stats` API. The harness prints a short summary to
# stderr and the full JSON report to stdout; this script also stores it under
# target\bench unless -Out points elsewhere.

param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string] $Video,

    [ValidateSet("idle", "notify", "hover", "playback")]
    [string] $Scenario = "playback",

    [int] $Frames = 240,
    [int] $Warmup = 10,
    [int] $SettleMs = 1000,
    [string] $Out,
    [switch] $DebugBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not $Out) {
        $Out = Join-Path "target\bench" "$Scenario.json"
    }

    $arguments = @("run")
    if (-not $DebugBuild) {
        $arguments += "--release"
    }
    $arguments += @(
        "--features", "bench",
        "--",
        $Video,
        "--bench-scenario", $Scenario,
        "--bench-frames", "$Frames",
        "--bench-warmup", "$Warmup",
        "--bench-settle-ms", "$SettleMs",
        "--bench-out", $Out
    )

    & cargo @arguments
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }

    Write-Host "bench: report written to $Out"
}
finally {
    Pop-Location
}
