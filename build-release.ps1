$ErrorActionPreference = "Stop"

$root = $PSScriptRoot
if (-not $root) { $root = (Get-Location).Path }

$cargoToml = Get-Content "$root\Cargo.toml" -Raw
if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $version = $Matches[1]
} else {
    $version = "0.0.0"
}

Write-Host "==> Compilando RustPowerToys v$version (release)..." -ForegroundColor Cyan
cargo build --release --manifest-path "$root\Cargo.toml"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> Compilando instalador RustPowerToys v$version (release)..." -ForegroundColor Cyan
cargo build --release --manifest-path "$root\installer\Cargo.toml"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$outDir = Join-Path $root "target\release\RustPowerToys"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

$appOut = Join-Path $outDir "rust-powertoys_v$version.exe"
$setupOut = Join-Path $outDir "rust-powertoys-setup_v$version.exe"

Copy-Item "$root\target\release\rust-powertoys.exe" $appOut -Force
Copy-Item "$root\installer\target\release\rust-powertoys-setup.exe" $setupOut -Force

Write-Host "==> Listo! Archivos en: $outDir" -ForegroundColor Green
Get-ChildItem $outDir | Select-Object Name, Length, LastWriteTime
