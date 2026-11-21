param(
    [Parameter(Mandatory = $false)]
    [string]$ExtensionId,

    [Parameter(Mandatory = $false)]
    [switch]$Release,

    [Parameter(Mandatory = $false)]
    [string]$HostPath
)

$ErrorActionPreference = "Stop"

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$profileDir = if ($Release) { "release" } else { "debug" }

if (-not $HostPath) {
    $HostPath = Join-Path $repoRoot "src-tauri\target\$profileDir\splicedm-host.exe"
}

if (-not (Test-Path $HostPath)) {
    Write-Host "Building splicedm-host ($profileDir)..."
    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    if (Test-Path $cargoBin) {
        $env:PATH = "$cargoBin;$env:PATH"
    }
    $cargoArgs = @("build", "--manifest-path", (Join-Path $repoRoot "src-tauri\Cargo.toml"), "--bin", "splicedm-host")
    if ($Release) { $cargoArgs += "--release" }
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to build splicedm-host binary."
    }
}

$resolvedHost = (Resolve-Path $HostPath).Path

if (-not $ExtensionId) {
    Write-Host ""
    Write-Host "Load the unpacked extension in Chrome first:" -ForegroundColor Cyan
    Write-Host "  1. Open chrome://extensions"
    Write-Host "  2. Enable 'Developer mode' (top-right)"
    Write-Host "  3. Click 'Load unpacked' and select: $(Join-Path $repoRoot 'extension')"
    Write-Host "  4. Copy the 32-character Extension ID shown on the SpliceDM card"
    Write-Host ""
    $ExtensionId = (Read-Host "Paste your Chrome/Edge Extension ID").Trim()
}

if ($ExtensionId -notmatch "^[a-p]{32}$") {
    throw "Invalid Chrome Extension ID '$ExtensionId'. Expected 32 lowercase letters (a-p) from chrome://extensions."
}

$manifestDir = Join-Path $env:LOCALAPPDATA "SpliceDM\native-messaging"
New-Item -ItemType Directory -Force -Path $manifestDir | Out-Null

$chromiumManifestPath = Join-Path $manifestDir "com.splicedm.host.chromium.json"
$firefoxManifestPath = Join-Path $manifestDir "com.splicedm.host.firefox.json"

$chromiumManifest = @{
    name            = "com.splicedm.host"
    description     = "SpliceDM Native Messaging Host"
    path            = $resolvedHost
    type            = "stdio"
    allowed_origins = @("chrome-extension://$ExtensionId/")
} | ConvertTo-Json -Depth 4

$firefoxManifest = @{
    name               = "com.splicedm.host"
    description        = "SpliceDM Native Messaging Host"
    path               = $resolvedHost
    type               = "stdio"
    allowed_extensions = @("splicedm@splicedm.app")
} | ConvertTo-Json -Depth 4

[System.IO.File]::WriteAllText($chromiumManifestPath, $chromiumManifest, (New-Object System.Text.UTF8Encoding($false)))
[System.IO.File]::WriteAllText($firefoxManifestPath, $firefoxManifest, (New-Object System.Text.UTF8Encoding($false)))

$registryTargets = @(
    @{ Name = "Google Chrome"; Key = "HKCU:\Software\Google\Chrome\NativeMessagingHosts\com.splicedm.host"; Manifest = $chromiumManifestPath },
    @{ Name = "Microsoft Edge"; Key = "HKCU:\Software\Microsoft\Edge\NativeMessagingHosts\com.splicedm.host"; Manifest = $chromiumManifestPath },
    @{ Name = "Brave Browser"; Key = "HKCU:\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.splicedm.host"; Manifest = $chromiumManifestPath },
    @{ Name = "Vivaldi"; Key = "HKCU:\Software\Vivaldi\NativeMessagingHosts\com.splicedm.host"; Manifest = $chromiumManifestPath },
    @{ Name = "Mozilla Firefox"; Key = "HKCU:\Software\Mozilla\NativeMessagingHosts\com.splicedm.host"; Manifest = $firefoxManifestPath }
)

foreach ($target in $registryTargets) {
    New-Item -Path $target.Key -Force | Out-Null
    Set-ItemProperty -Path $target.Key -Name "(Default)" -Value $target.Manifest
    Write-Host "Registered $($target.Name): $($target.Key) -> $($target.Manifest)" -ForegroundColor Green
}

Write-Host ""
Write-Host "Native Messaging Host installed successfully!" -ForegroundColor Green
Write-Host "Host binary:  $resolvedHost"
Write-Host "Extension ID: $ExtensionId"
