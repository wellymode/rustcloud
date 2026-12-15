param(
    [switch]$SkipAppBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root

try {
    if (-not $SkipAppBuild) {
        Write-Host "[1/3] Building RustCloud release binary..."
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "RustCloud release build failed" }
    }

    $cargoToml = Get-Content (Join-Path $root "Cargo.toml") -Raw
    $verMatch = [regex]::Match($cargoToml, 'version\s*=\s*"([^"]+)"')
    $version = if ($verMatch.Success) { $verMatch.Groups[1].Value } else { "0.1.0" }

    Write-Host "[2/3] Building native Windows installer (rustcloud-setup)..."
    cargo build --release --manifest-path (Join-Path $PSScriptRoot "Cargo.toml")
    if ($LASTEXITCODE -ne 0) { throw "Installer build failed" }

    Write-Host "[3/3] Packaging dist/RustCloud-Setup-$version.exe..."
    $distDir = Join-Path $root "dist"
    New-Item -ItemType Directory -Force -Path $distDir | Out-Null
    $srcExe = Join-Path $PSScriptRoot "target\release\rustcloud-setup.exe"
    $outExe = Join-Path $distDir "RustCloud-Setup-$version.exe"
    Copy-Item -Force $srcExe $outExe

    $sizeMb = [math]::Round((Get-Item $outExe).Length / 1MB, 2)
    Write-Host "Done: $outExe ($sizeMb MB)"
} finally {
    Pop-Location
}
