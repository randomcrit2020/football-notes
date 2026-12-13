<#
.SYNOPSIS
  Cut test frames and short clips from a broadcast recording into samples/ (git-ignored).

.DESCRIPTION
  Broadcast footage is copyrighted: the output stays local and is never committed.
  Frames are exact-frame PNGs at source resolution; clips are re-encoded H.264
  so they start exactly at the requested time.

  The defaults are wide pitch shots picked from the Match of the Day recording of
  2026-12-12 (Man City v Chelsea, Ipswich v Newcastle, Fulham v Brentford).
  Times are seconds from the start of the recording.

.EXAMPLE
  ./scripts/cut-samples.ps1
.EXAMPLE
  ./scripts/cut-samples.ps1 -Recording 'D:\other.mkv' -Frames @{ 'test-0100' = 100 } -Clips @{}
#>
param(
    [string]$Recording = 'Z:\dispatcharr\data\recordings\TV_Shows\Match of the Day  12122026\20261213_080000.mkv',
    [string]$OutDir = (Join-Path $PSScriptRoot '..\samples'),
    [hashtable]$Frames = [ordered]@{
        'motd1212-mci-che-0245' = 165
        'motd1212-mci-che-0400' = 240
        'motd1212-mci-che-0520' = 320
        'motd1212-mci-che-0700' = 420
        # BBC's own telestration on screen: reference for markup style, not for detection tests
        'motd1212-mci-che-1700-bbc-analysis' = 1020
        'motd1212-ips-new-2355' = 1435
        'motd1212-ips-new-2420' = 1460
        'motd1212-ips-new-2800' = 1680
        'motd1212-ful-bre-3420' = 2060
        'motd1212-ful-bre-3720' = 2240
    },
    # name = @(start_seconds, duration_seconds)
    [hashtable]$Clips = [ordered]@{
        'motd1212-mci-che-0518' = @(318, 8)
        'motd1212-ips-new-2418' = @(1458, 8)
        'motd1212-ful-bre-3418' = @(2058, 6)   # camera cuts to the crowd after ~6.5 s
    }
)

$ErrorActionPreference = 'Stop'
if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) { throw 'ffmpeg not found on PATH' }
if (-not (Test-Path -LiteralPath $Recording)) { throw "Recording not found: $Recording" }

$framesDir = Join-Path $OutDir 'frames'
$clipsDir = Join-Path $OutDir 'clips'
New-Item -ItemType Directory -Force $framesDir, $clipsDir | Out-Null

foreach ($name in $Frames.Keys) {
    $out = Join-Path $framesDir "$name.png"
    if (Test-Path $out) { Write-Host "skip  $name.png (exists)"; continue }
    # -ss before -i seeks fast; ffmpeg still decodes to the exact frame.
    ffmpeg -hide_banner -loglevel error -ss $Frames[$name] -i $Recording -frames:v 1 $out
    if ($LASTEXITCODE -ne 0) { throw "ffmpeg failed for frame $name" }
    Write-Host "frame $name.png"
}

foreach ($name in $Clips.Keys) {
    $out = Join-Path $clipsDir "$name.mp4"
    if (Test-Path $out) { Write-Host "skip  $name.mp4 (exists)"; continue }
    $start, $dur = $Clips[$name]
    ffmpeg -hide_banner -loglevel error -ss $start -i $Recording -t $dur `
        -c:v libx264 -crf 18 -preset fast -pix_fmt yuv420p -an $out
    if ($LASTEXITCODE -ne 0) { throw "ffmpeg failed for clip $name" }
    Write-Host "clip  $name.mp4"
}
