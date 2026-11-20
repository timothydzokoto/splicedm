$ErrorActionPreference = "Stop"

$targetTriple = "x86_64-pc-windows-msvc"
$binDir = Join-Path $PSScriptRoot "..\src-tauri\binaries"
New-Item -ItemType Directory -Force -Path $binDir | Out-Null

$ytDlpDest = Join-Path $binDir "yt-dlp-$targetTriple.exe"
$ffmpegDest = Join-Path $binDir "ffmpeg-$targetTriple.exe"

if (-not (Test-Path $ytDlpDest)) {
    Write-Host "Downloading official yt-dlp binary..."
    Invoke-WebRequest `
        -Uri "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe" `
        -OutFile $ytDlpDest `
        -UseBasicParsing
    Write-Host "Saved $ytDlpDest"
} else {
    Write-Host "yt-dlp sidecar already present: $ytDlpDest"
}

if (-not (Test-Path $ffmpegDest)) {
    Write-Host "Downloading official static ffmpeg build (BtbN GPL win64)..."
    $tempZip = Join-Path $env:TEMP "splicedm-ffmpeg-$PID.zip"
    $tempExtract = Join-Path $env:TEMP "splicedm-ffmpeg-$PID"
    try {
        Invoke-WebRequest `
            -Uri "https://github.com/BtbN/FFmpeg-Builds/releases/latest/download/ffmpeg-master-latest-win64-gpl.zip" `
            -OutFile $tempZip `
            -UseBasicParsing

        Expand-Archive -Path $tempZip -DestinationPath $tempExtract -Force
        $ffmpegExe = Get-ChildItem -Path $tempExtract -Recurse -Filter "ffmpeg.exe" | Select-Object -First 1
        if (-not $ffmpegExe) {
            throw "Could not find ffmpeg.exe inside downloaded archive."
        }
        Copy-Item -Path $ffmpegExe.FullName -Destination $ffmpegDest -Force
        Write-Host "Saved $ffmpegDest"
    } finally {
        if (Test-Path $tempZip) { Remove-Item -Force $tempZip }
        if (Test-Path $tempExtract) { Remove-Item -Recurse -Force $tempExtract }
    }
} else {
    Write-Host "ffmpeg sidecar already present: $ffmpegDest"
}

Write-Host "Sidecars ready."
