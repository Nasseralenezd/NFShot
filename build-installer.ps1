# Builds nfshot.exe (release) and the installer into dist\.
# Needs Rust and NSIS (makensis on PATH, or pass -Makensis).
param([string]$Makensis = "makensis")

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
# Rust puts source paths in its error messages; keep the builder's user name out of them.
$env:RUSTFLAGS = "$env:RUSTFLAGS --remap-path-prefix=$PSScriptRoot=nfshot --remap-path-prefix=$env:USERPROFILE=~".Trim()
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot "target" }
$exe = Join-Path $target "release\nfshot.exe"
New-Item -ItemType Directory -Force dist | Out-Null
# makensis switches to the script's folder itself, so paths inside it are relative to installer\.
& $Makensis /V2 "/DVERSION=$version" "/DEXE=$exe" (Join-Path $PSScriptRoot "installer\nfshot.nsi")
if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
Get-Item "dist\NFShot_${version}_x64-setup.exe"
