# Builds the portable Windows executable: dist\AutoKey_windows_v<version>.exe, e.g. AutoKey_windows_v1.0.0.exe
# (the version comes from Cargo.toml).
#
# Requirements: Rust (https://rustup.rs) with the MSVC toolchain
# (Visual Studio Build Tools with the "Desktop development with C++" workload).
#
# Usage:  powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1

$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$match = Select-String -Path "Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
if (-not $match) { throw "Cargo.toml has no package version" }
$version = $match.Matches[0].Groups[1].Value

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
$output = "dist\AutoKey_windows_v$version.exe"
New-Item -ItemType Directory -Force "dist" | Out-Null
Copy-Item (Join-Path $targetDir "release\autokey.exe") $output -Force

$exe = Get-Item $output
Write-Output ("Built {0} ({1:N1} MB)" -f $exe.FullName, ($exe.Length / 1MB))
