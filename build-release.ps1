$ErrorActionPreference = "Stop"

$root = $PSScriptRoot
if (-not $root) { $root = (Get-Location).Path }

Write-Host "==> Compilando RustPowerToys (release)..." -ForegroundColor Cyan
cargo build --release --manifest-path "$root\Cargo.toml"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> Compilando instalador RustPowerToys (release)..." -ForegroundColor Cyan
cargo build --release --manifest-path "$root\installer\Cargo.toml"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$outDir = Join-Path $root "target\release\RustPowerToys"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

Copy-Item "$root\target\release\rust-powertoys.exe" "$outDir\rust-powertoys.exe" -Force
Copy-Item "$root\installer\target\release\rust-powertoys-setup.exe" "$outDir\rust-powertoys-setup.exe" -Force

Write-Host "==> Listo! Archivos en: $outDir" -ForegroundColor Green
Get-ChildItem $outDir | Select-Object Name, Length, LastWriteTime
