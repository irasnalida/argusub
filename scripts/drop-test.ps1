<#
.SYNOPSIS
    Exercise drag-and-drop file opening through the debug automation bridge.

.DESCRIPTION
    Builds temporary fixtures, injects platform file-drop events and checks the
    editor state after each drop:

      * a video drop auto-loads its sibling subtitle when none is open
      * a subtitle drop keeps the loaded video
      * a video drop keeps the loaded subtitle (no sibling replacement)
      * a multi-file drop opens only the first supported file
      * an unsupported file is reported and leaves the document alone
      * a video drop does not prompt on a modified subtitle
      * a subtitle drop still prompts on a modified subtitle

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

# Shares its stem with episode.srt, so opening it auto-loads that sibling.
$video = Join-Path $root 'episode.mkv'
Set-Content -Path $video -Value '' -NoNewline

$unsupported = Join-Path $root 'notes.txt'
Set-Content -Path $unsupported -Value 'not a file type the editor opens'

function Get-State($Session) {
    (Send-ArgusubCommand -Session $Session -Command @{ cmd = 'state' }).result
}

function Test-UnsavedWindow($Session) {
    (Send-ArgusubCommand -Session $Session -Command @{ cmd = 'custom'; name = 'window-tree'; args = @{ target = 'unsaved' } }).ok
}

$session = Start-ArgusubAutomation -Exe $Exe -Bounds $Bounds
try {
    $state = Get-State $session
    if ($state.cue_count -ne 0) { throw "expected an empty document, got $($state.cue_count) cues" }

    # A video with no document open picks up its sibling subtitle.
    Send-ArgusubDrop -Session $session -Paths $video | Out-Null
    Start-Sleep -Milliseconds 600
    $state = Get-State $session
    if (-not $state.video.EndsWith('episode.mkv')) { throw "video drop did not reach the player: $($state.video)" }
    if (-not $state.subtitle.EndsWith('episode.srt')) { throw "sibling subtitle not loaded: $($state.subtitle)" }
    if ($state.cue_count -ne 2) { throw "sibling subtitle: expected 2 cues, got $($state.cue_count)" }
    "video with sibling subtitle: ok"

    # A subtitle replaces the document but keeps the video.
    Send-ArgusubDrop -Session $session -Paths $second | Out-Null
    Start-Sleep -Milliseconds 400
    $state = Get-State $session
    if (-not $state.video.EndsWith('episode.mkv')) { throw "subtitle drop unloaded the video: $($state.video)" }
    if (-not $state.subtitle.EndsWith('second.srt')) { throw "subtitle drop loaded $($state.subtitle)" }
    if ($state.cue_count -ne 1) { throw "subtitle drop: expected 1 cue, got $($state.cue_count)" }
    "subtitle keeps video: ok"

    # A video replaces the player but must not replace the loaded subtitle.
    Send-ArgusubDrop -Session $session -Paths $video | Out-Null
    Start-Sleep -Milliseconds 500
    $state = Get-State $session
    if (-not $state.video.EndsWith('episode.mkv')) { throw "video drop did not reach the player: $($state.video)" }
    if (-not $state.subtitle.EndsWith('second.srt')) { throw "video drop replaced the subtitle: $($state.subtitle)" }
    if ($state.cue_count -ne 1) { throw "video drop changed the cue count: $($state.cue_count)" }
    "video keeps subtitle: ok"

    # A multi-file drop opens only the first supported file.
    Send-ArgusubDrop -Session $session -Paths @($unsupported, $first) | Out-Null
    Start-Sleep -Milliseconds 400
    $state = Get-State $session
    if ($state.cue_count -ne 2) { throw "multi drop: expected 2 cues, got $($state.cue_count)" }
    if (-not $state.subtitle.EndsWith('episode.srt')) { throw "multi drop loaded $($state.subtitle)" }
    if (-not $state.video.EndsWith('episode.mkv')) { throw "multi drop unloaded the video" }
    "multi drop: ok"

    Send-ArgusubDrop -Session $session -Paths $unsupported | Out-Null
    Start-Sleep -Milliseconds 250
    $state = Get-State $session
    if ($state.status -notlike 'Unsupported file: notes.txt*') { throw "unsupported status: $($state.status)" }
    if (-not $state.subtitle.EndsWith('episode.srt')) { throw "unsupported drop replaced the document" }
    "unsupported drop: ok"

    # A video drop keeps modified subtitles without prompting.
    Send-ArgusubCommand -Session $session -Command @{ cmd = 'action'; name = 'insert-line-after' } | Out-Null
    $state = Get-State $session
    if (-not $state.modified) { throw "the document was not modified" }
    $cues_before = $state.cue_count

    Send-ArgusubDrop -Session $session -Paths $video | Out-Null
    Start-Sleep -Milliseconds 500
    $state = Get-State $session
    if (Test-UnsavedWindow $session) { throw "video drop prompted for unsaved changes" }
    if (-not $state.subtitle.EndsWith('episode.srt')) { throw "video drop replaced the modified subtitle" }
    if ($state.cue_count -ne $cues_before) { throw "video drop changed the cue count" }
    "modified video drop: ok"

    # A subtitle drop still replaces the document, so it must prompt.
    Send-ArgusubDrop -Session $session -Paths $second | Out-Null
    Start-Sleep -Milliseconds 400
    $state = Get-State $session
    if (-not $state.subtitle.EndsWith('episode.srt')) { throw "dirty subtitle drop opened without prompting" }
    if (-not (Test-UnsavedWindow $session)) { throw "unsaved prompt missing" }
    "dirty subtitle drop prompt: ok"

    "drag and drop: all checks passed"
} finally {
    $stderr = Stop-ArgusubAutomation -Session $session
    if ($stderr) {
        Write-Host '--- app trace ---'
        Write-Host $stderr
    }
}
