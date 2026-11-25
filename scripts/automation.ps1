<#
.SYNOPSIS
    Drive argusub through its debug automation channel.

.DESCRIPTION
    Starts argusub with --automation, sends line-delimited JSON commands over
    stdin and reads the JSON responses from stdout. The app must be built with
    the automation feature:

        cargo build --features automation

    The window opens without taking focus by default. Pass -Focus to let it
    activate, or leave the window on a virtual display via -Bounds.

    Load the functions first (bypass the script policy for this process only):

        Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass -Force
        . .\scripts\automation.ps1

    The app still needs the libass DLL directory on PATH:
    H:\.dev\vcpkg\installed\x64-windows\bin

.EXAMPLE
    $s = Start-ArgusubAutomation -AppArguments 'target\automation\test.srt'
    Send-ArgusubCommand -Session $s -Command @{ cmd = 'click'; x = 400; y = 570 }
    Send-ArgusubCommand -Session $s -Command @{ cmd = 'type'; text = 'Hola' }
    Save-ArgusubScreenshot -Session $s -Path 'target\automation\shot.png'
    Send-ArgusubDrop -Session $s -Paths 'target\automation\episode.ass'
    Stop-ArgusubAutomation -Session $s
#>
[CmdletBinding()]
param()

function Start-ArgusubAutomation {
    [CmdletBinding()]
    param(
        [string]$Exe = (Join-Path $PSScriptRoot '..\target\debug\argusub.exe'),
        [string]$AppArguments = '',
        [string]$Bounds = '40,40,1280,820',
        [switch]$Focus
    )

    if (-not (Test-Path $Exe)) {
        throw "argusub not found at $Exe. Run: cargo build --features automation"
    }

    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = (Resolve-Path $Exe).Path
    $psi.Arguments = if ([string]::IsNullOrWhiteSpace($AppArguments)) {
        '--automation'
    } else {
        "$AppArguments --automation"
    }
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $psi.Environment['ARGUSUB_WINDOW_BOUNDS'] = $Bounds
    $psi.Environment['ARGUSUB_WINDOW_FOCUS'] = if ($Focus) { '1' } else { '0' }

    $process = [System.Diagnostics.Process]::Start($psi)
    $session = [pscustomobject]@{
        Process = $process
        Stderr  = $process.StandardError.ReadToEndAsync()
    }

    # Give the window time to lay out before the first click.
    Start-Sleep -Milliseconds 800

    # Fail early when the binary was built without the automation feature:
    # it ignores --automation and never answers stdin.
    try {
        Send-ArgusubCommand -Session $session -Command @{ cmd = 'ping' } -TimeoutMs 5000 | Out-Null
    } catch {
        if (-not $process.HasExited) {
            $process.Kill()
        }
        throw
    }

    return $session
}

function Send-ArgusubCommand {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] $Session,
        [Parameter(Mandatory)] [hashtable]$Command,
        [int]$TimeoutMs = 10000
    )

    if ($Session.Process.HasExited) {
        throw "argusub has exited (code $($Session.Process.ExitCode))"
    }

    $json = $Command | ConvertTo-Json -Compress -Depth 8
    $Session.Process.StandardInput.WriteLine($json)
    $Session.Process.StandardInput.Flush()

    $read = $Session.Process.StandardOutput.ReadLineAsync()
    if (-not $read.Wait($TimeoutMs)) {
        throw "argusub did not answer within ${TimeoutMs}ms. Rebuild with: cargo build --features automation"
    }
    $line = $read.Result
    if ($null -eq $line) {
        throw "argusub closed stdout (exited: $($Session.Process.HasExited))"
    }
    return $line | ConvertFrom-Json
}

function Save-ArgusubScreenshot {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] $Session,
        [Parameter(Mandatory)] [string]$Path,
        # Paste the current video frame into the video pane. Native surfaces are
        # not part of GPUI's render_to_image, so a plain screenshot leaves the
        # video area black.
        [switch]$IncludeVideo,
        # Frame timestamp for -IncludeVideo; defaults to the playhead.
        [long]$TimeMs = -1
    )

    if ($IncludeVideo) {
        $customArgs = @{ path = $Path }
        if ($TimeMs -ge 0) {
            $customArgs['time_ms'] = $TimeMs
        }
        $response = Send-ArgusubCommand -Session $Session -Command @{
            cmd  = 'custom'
            name = 'screenshot-combined'
            args = $customArgs
        }
    } else {
        $response = Send-ArgusubCommand -Session $Session -Command @{
            cmd  = 'screenshot'
            path = $Path
        }
    }
    if (-not $response.ok) {
        throw $response.error
    }
    return $response.result.path
}

function Send-ArgusubDrop {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] $Session,
        [Parameter(Mandatory)] [string[]]$Paths,
        [float]$X = 400,
        [float]$Y = 300,
        [int]$TimeoutMs = 10000
    )

    return Send-ArgusubCommand -Session $Session -Command @{
        cmd   = 'drop'
        paths = $Paths
        x     = $X
        y     = $Y
    } -TimeoutMs $TimeoutMs
}

function Stop-ArgusubAutomation {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] $Session,
        [int]$TimeoutMs = 5000
    )

    if (-not $Session.Process.HasExited) {
        try {
            Send-ArgusubCommand -Session $Session -Command @{ cmd = 'quit' } | Out-Null
        } catch {
        }
        if (-not $Session.Process.WaitForExit($TimeoutMs)) {
            $Session.Process.Kill()
        }
    }

    try {
        return $Session.Stderr.GetAwaiter().GetResult()
    } catch {
        return ''
    }
}
