<#
.SYNOPSIS
    Drive a GPUI Fast app through gpui-automation.

.DESCRIPTION
    Starts the host executable with the automation bridge enabled, sends
    line-delimited JSON commands over stdin, and reads the JSON responses from
    stdout. The host must include gpui-automation and call
    gpui_automation::start().

    Load the functions first:

        Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass -Force
        . .\scripts\automation.ps1

.EXAMPLE
    $s = Start-GpuiAutomation -Exe .\target\debug\myapp.exe -Environment @{
        MYAPP_WINDOW_BOUNDS = '40,40,1280,820'
        MYAPP_WINDOW_FOCUS  = '0'
    }
    Send-GpuiCommand -Session $s -Command @{ cmd = 'state' }
    Save-GpuiScreenshot -Session $s -Path 'target\automation\shot.png'
    Stop-GpuiAutomation -Session $s
#>
[CmdletBinding()]
param()

function Start-GpuiAutomation {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] [string]$Exe,
        [string]$AppArguments = '',
        [string]$AutomationArgument = '--automation',
        [hashtable]$Environment = @{}
    )

    if (-not (Test-Path $Exe)) {
        throw "host not found at $Exe. Build it with the automation feature first."
    }

    $arguments = @()
    if (-not [string]::IsNullOrWhiteSpace($AppArguments)) {
        $arguments += $AppArguments
    }
    if (-not [string]::IsNullOrWhiteSpace($AutomationArgument)) {
        $arguments += $AutomationArgument
    }

    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = (Resolve-Path $Exe).Path
    $psi.Arguments = $arguments -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $psi.Environment['GPUI_AUTOMATION'] = '1'
    foreach ($key in $Environment.Keys) {
        $psi.Environment[$key] = [string]$Environment[$key]
    }

    $process = [System.Diagnostics.Process]::Start($psi)
    $session = [pscustomobject]@{
        Process = $process
        Stderr  = $process.StandardError.ReadToEndAsync()
    }

    # Give the window time to lay out before the first click.
    Start-Sleep -Milliseconds 800

    # Fail early when the bridge was not compiled in: the host ignores the
    # automation argument and never answers stdin.
    try {
        Send-GpuiCommand -Session $session -Command @{ cmd = 'ping' } -TimeoutMs 5000 | Out-Null
    } catch {
        if (-not $process.HasExited) {
            $process.Kill()
        }
        throw
    }

    return $session
}

function Send-GpuiCommand {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] $Session,
        [Parameter(Mandatory)] [hashtable]$Command,
        [int]$TimeoutMs = 10000
    )

    if ($Session.Process.HasExited) {
        throw "host exited (code $($Session.Process.ExitCode))"
    }

    $json = $Command | ConvertTo-Json -Compress -Depth 8
    $Session.Process.StandardInput.WriteLine($json)
    $Session.Process.StandardInput.Flush()

    $read = $Session.Process.StandardOutput.ReadLineAsync()
    if (-not $read.Wait($TimeoutMs)) {
        throw "host did not answer within ${TimeoutMs}ms. Was it built with the automation bridge?"
    }
    $line = $read.Result
    if ($null -eq $line) {
        throw "host closed stdout (exited: $($Session.Process.HasExited))"
    }
    return $line | ConvertFrom-Json
}

function Save-GpuiScreenshot {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] $Session,
        [Parameter(Mandatory)] [string]$Path
    )

    $response = Send-GpuiCommand -Session $Session -Command @{
        cmd  = 'screenshot'
        path = $Path
    }
    if (-not $response.ok) {
        throw $response.error
    }
    return $response.result.path
}

function Stop-GpuiAutomation {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] $Session,
        [int]$TimeoutMs = 5000
    )

    if (-not $Session.Process.HasExited) {
        try {
            Send-GpuiCommand -Session $Session -Command @{ cmd = 'quit' } | Out-Null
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
