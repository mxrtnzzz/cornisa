# Builds dist\cornisa-setup-<version>.exe: first the programs, then the installer that carries them.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    cargo build --release; if ($LASTEXITCODE) { throw 'cargo build' }
    cargo build --release -p cornisa-setup; if ($LASTEXITCODE) { throw 'cargo build -p cornisa-setup' }
    $carried = (Get-Item target\release\cornisa.exe, target\release\cornisa-guardian.exe | Measure-Object Length -Sum).Sum
    if ((Get-Item target\release\cornisa-setup.exe).Length -le $carried) { throw 'the installer does not carry the programs' }
    $version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
    New-Item -ItemType Directory -Force dist | Out-Null
    Copy-Item target\release\cornisa-setup.exe "dist\cornisa-setup-$version.exe" -Force
    Get-Item "dist\cornisa-setup-$version.exe" | Select-Object FullName, Length
} finally { Pop-Location }
