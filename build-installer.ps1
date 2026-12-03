# Builds the release executables and the Portfifine installer (dist\Portfifine-Setup-<version>.exe).
# Needs: Rust (MSVC), Windows SDK, Inno Setup 6.
param([string]$Version)

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

if (-not $Version) {
    $match = Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    $Version = $match.Matches[0].Groups[1].Value
}
Write-Host "Portfifine $Version"

cargo build --release --workspace
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$iscc = @(
    (Get-Command iscc -ErrorAction SilentlyContinue).Source,
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 (ISCC.exe) not found: https://jrsoftware.org/isdl.php' }

& $iscc "/DAppVersion=$Version" 'installer\portfifine.iss'
if ($LASTEXITCODE -ne 0) { throw 'ISCC failed' }

$setup = Join-Path $PSScriptRoot "dist\Portfifine-Setup-$Version.exe"
Write-Host "Instalador: $setup ($([math]::Round((Get-Item $setup).Length / 1MB, 1)) MB)"
