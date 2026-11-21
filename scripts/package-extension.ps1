$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
Add-Type -AssemblyName System.IO.Compression.FileSystem

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$extDir = Join-Path $repoRoot "extension"
$manifestPath = Join-Path $extDir "manifest.json"
$manifest = Get-Content -Path $manifestPath -Raw | ConvertFrom-Json
$version = $manifest.version

Write-Host "Building SpliceDM Browser Companion v$version..."
Push-Location $extDir
try {
    & pnpm run build
    if ($LASTEXITCODE -ne 0) {
        throw "Extension build failed."
    }
} finally {
    Pop-Location
}

$outDir = Join-Path $repoRoot "dist-release"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

$stageDir = Join-Path $env:TEMP "splicedm-ext-stage-$PID"
$zipPath = Join-Path $outDir "splicedm-extension-v$version.zip"

try {
    New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
    Copy-Item -Path (Join-Path $extDir "manifest.json") -Destination $stageDir
    Copy-Item -Path (Join-Path $extDir "popup.html") -Destination $stageDir
    Copy-Item -Path (Join-Path $extDir "popup.css") -Destination $stageDir
    Copy-Item -Path (Join-Path $extDir "icons") -Destination (Join-Path $stageDir "icons") -Recurse
    Copy-Item -Path (Join-Path $extDir "dist") -Destination (Join-Path $stageDir "dist") -Recurse

    if (Test-Path $zipPath) {
        Remove-Item -Force $zipPath
    }
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $stageDir,
        $zipPath,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $false
    )
    Write-Host "Packaged store-ready extension archive: $zipPath" -ForegroundColor Green
} finally {
    if (Test-Path $stageDir) {
        Remove-Item -Recurse -Force $stageDir
    }
}
