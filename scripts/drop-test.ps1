<#
.SYNOPSIS
    Exercise drag-and-drop file opening through the debug automation bridge.

.DESCRIPTION
    Builds temporary fixtures, injects platform file-drop events and checks the
    editor state after each drop:

      * a subtitle drop loads its cues
      * a multi-file drop opens only the first supported file
      * an unsupported file is reported and leaves the document alone
      * a video drop reaches the video surface
      * dropping onto a modified document opens the unsaved-changes prompt

    Requires a debug build with the automation feature and the FFmpeg/libass
    DLLs on PATH:

        cargo build --features automation
        .\scripts\drop-test.ps1

.EXAMPLE
    .\scripts\drop-test.ps1 -Exe target\debug\argusub.exe
#>
[CmdletBinding()]
param(
    [string]$Exe,
    [string]$Bounds = '40,40,1280,820'
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'automation.ps1')

if ([string]::IsNullOrWhiteSpace($Exe)) {
    $Exe = Join-Path $PSScriptRoot '..\target\debug\argusub.exe'
}
if (-not (Test-Path $Exe)) {
    throw "argusub not found at $Exe. Run: cargo build --features automation"
}

$root = Join-Path $PSScriptRoot '..\target\automation\drop-test'
New-Item -ItemType Directory -Force -Path $root | Out-Null

$first = Join-Path $root 'episode.srt'
@'
1
00:00:01,000 --> 00:00:02,000
Hello

2
00:00:03,000 --> 00:00:04,000
World
'@ | Set-Content -Path $first -Encoding utf8

$second = Join-Path $root 'second.srt'
@'
1
00:00:05,000 --> 00:00:06,000
Second
'@ | Set-Content -Path $second -Encoding utf8

$video = Join-Path $root 'fake.mkv'
Set-Content -Path $video -Value '' -NoNewline

$unsupported = Join-Path $root 'notes.txt'
Set-Content -Path $unsupported -Value 'not a file type the editor opens'

function Get-State($Session) {
    (Send-ArgusubCommand -Session $Session -Command @{ cmd = 'state' }).result
}

$session = Start-ArgusubAutomation -Exe $Exe -Bounds $Bounds
try {
    $state = Get-State $session
    if ($state.cue_count -ne 0) { throw "expected an empty document, got $($state.cue_count) cues" }

    Send-ArgusubDrop -Session $session -Paths $first | Out-Null
    Start-Sleep -Milliseconds 400
    $state = Get-State $session
    if ($state.cue_count -ne 2) { throw "subtitle drop: expected 2 cues, got $($state.cue_count)" }
    if (-not $state.subtitle.EndsWith('episode.srt')) { throw "subtitle drop loaded $($state.subtitle)" }
    "subtitle drop: ok"

    # A multi-file drop opens only the first supported file.
    Send-ArgusubDrop -Session $session -Paths @($unsupported, $second) | Out-Null
    Start-Sleep -Milliseconds 400
    $state = Get-State $session
    if ($state.cue_count -ne 1) { throw "multi drop: expected 1 cue, got $($state.cue_count)" }
    if (-not $state.subtitle.EndsWith('second.srt')) { throw "multi drop loaded $($state.subtitle)" }
    "multi drop: ok"

    Send-ArgusubDrop -Session $session -Paths $unsupported | Out-Null
    Start-Sleep -Milliseconds 250
    $state = Get-State $session
    if ($state.status -notlike 'Unsupported file: notes.txt*') { throw "unsupported status: $($state.status)" }
    if (-not $state.subtitle.EndsWith('second.srt')) { throw "unsupported drop replaced the document" }
    "unsupported drop: ok"

    Send-ArgusubDrop -Session $session -Paths $video | Out-Null
    Start-Sleep -Milliseconds 600
    $state = Get-State $session
    if (-not $state.video.EndsWith('fake.mkv')) { throw "video drop did not reach the player: $($state.video)" }
    "video drop: ok"

    # Reopen the cues, mark them dirty, then drop another subtitle.
    Send-ArgusubDrop -Session $session -Paths $first | Out-Null
    Start-Sleep -Milliseconds 300
    Send-ArgusubCommand -Session $session -Command @{ cmd = 'action'; name = 'insert-line-after' } | Out-Null
    $state = Get-State $session
    if (-not $state.modified) { throw "the document was not modified" }

    Send-ArgusubDrop -Session $session -Paths $second | Out-Null
    Start-Sleep -Milliseconds 400
    $state = Get-State $session
    if (-not $state.subtitle.EndsWith('episode.srt')) { throw "dirty drop opened without prompting" }
    $tree = Send-ArgusubCommand -Session $session -Command @{ cmd = 'custom'; name = 'window-tree'; args = @{ target = 'unsaved' } }
    if (-not $tree.ok) { throw "unsaved prompt missing: $($tree.error)" }
    "dirty drop prompt: ok"

    "drag and drop: all checks passed"
} finally {
    $stderr = Stop-ArgusubAutomation -Session $session
    if ($stderr) {
        Write-Host '--- app trace ---'
        Write-Host $stderr
    }
}
