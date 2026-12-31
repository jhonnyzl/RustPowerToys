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

Move-Item "$root\target\release\RustPowerToys.exe" "$outDir\RustPowerToys.exe" -Force
Move-Item "$root\installer\target\release\RustPowerToys-setup.exe" "$outDir\RustPowerToys-setup.exe" -Force

# Limpiar ejecutables antiguos / sobrantes
Remove-Item "$root\target\release\rust-powertoys.exe",
            "$root\target\release\rust-powertoys-setup.exe",
            "$root\installer\target\release\rust-powertoys-setup.exe",
            "$outDir\rust-powertoys.exe",
            "$outDir\rust-powertoys-setup.exe" -Force -ErrorAction SilentlyContinue

Write-Host "==> Listo! Archivos en: $outDir" -ForegroundColor Green
Get-ChildItem $outDir | Select-Object Name, Length, LastWriteTime
