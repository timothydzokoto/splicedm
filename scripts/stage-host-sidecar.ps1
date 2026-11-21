param(
    [Parameter(Mandatory = $false)]
    [switch]$Release,

    [Parameter(Mandatory = $false)]
    [string]$TargetTriple = "x86_64-pc-windows-msvc"
)

$ErrorActionPreference = "Stop"

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$profileDir = if ($Release) { "release" } else { "debug" }

$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $cargoBin) {
    $env:PATH = "$cargoBin;$env:PATH"
}

$cargoArgs = @(
    "build",
    "--manifest-path", (Join-Path $repoRoot "src-tauri\Cargo.toml"),
    "--bin", "splicedm-host"
)
if ($Release) {
    $cargoArgs += "--release"
}

$binDir = Join-Path $repoRoot "src-tauri\binaries"
New-Item -ItemType Directory -Force -Path $binDir | Out-Null
$destBin = Join-Path $binDir "splicedm-native-host-$TargetTriple.exe"
if (-not (Test-Path $destBin)) {
    # Create an empty placeholder so tauri-build's externalBin check succeeds on clean checkouts.
    New-Item -ItemType File -Path $destBin -Force | Out-Null
}

Write-Host "Building splicedm-host ($profileDir)..."
& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) {
    throw "Failed to build splicedm-host."
}

$srcBin = Join-Path $repoRoot "src-tauri\target\$profileDir\splicedm-host.exe"
Copy-Item -Path $srcBin -Destination $destBin -Force
Write-Host "Staged Native Messaging host sidecar: $destBin" -ForegroundColor Green
