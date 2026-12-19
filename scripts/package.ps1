# Builds the release executable and the installer, then assembles .\dist:
#   dist\cairn.exe            portable executable
#   dist\cairn-setup.exe      per-user installer
#   dist\Cairn-<version>-portable.zip
# Uses two build jobs to stay light on laptops.

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
Write-Host "Packaging Cairn $version"

# Keep this computer's folder names (and so the user name) out of the programs.
$env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$env:USERPROFILE=~", "--remap-path-prefix=$root=cairn") -join [char]0x1f

cargo build --release -j 2 --bin cairn
if ($LASTEXITCODE -ne 0) { throw "release build failed" }
cargo build --release -j 2 -p cairn-setup
if ($LASTEXITCODE -ne 0) { throw "installer build failed" }

New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\cairn.exe dist\cairn.exe -Force
Copy-Item target\release\cairn-setup.exe dist\cairn-setup.exe -Force

$staging = Join-Path $env:TEMP "cairn-portable-$version"
if (Test-Path $staging) { Remove-Item $staging -Recurse -Force }
New-Item -ItemType Directory -Force $staging | Out-Null
Copy-Item target\release\cairn.exe, README.md, LICENSES.md $staging
New-Item -ItemType File (Join-Path $staging 'cairn.portable') | Out-Null
$zip = "dist\Cairn-$version-portable.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path (Join-Path $staging '*') -DestinationPath $zip
Remove-Item $staging -Recurse -Force

# Checksums for this version's files only (not the checksum file itself).
Get-ChildItem dist -File | Where-Object { $_.Name -in @('cairn.exe', 'cairn-setup.exe', "Cairn-$version-portable.zip") } | ForEach-Object {
    $hash = (Get-FileHash $_.FullName -Algorithm SHA256).Hash
    "{0,-40} {1,10:N0} KB  {2}" -f $_.Name, ($_.Length / 1KB), $hash
} | Tee-Object -FilePath dist\SHA256SUMS.txt
