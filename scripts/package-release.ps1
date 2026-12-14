# Builds the Windows release zip: the app without the models (it downloads them on first open),
# with README.txt, the licence and the third-party notices. Writes
# target\package\football-notes-<version>-windows-x64.zip and prints its SHA-256.
#
#   ./scripts/package-release.ps1
#
# The models are published separately (a models-N release, see docs/dev-setup.md).
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)

$version = (Select-String Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$models = (Select-String crates/api/src/fetch.rs -Pattern 'pub const RELEASE: &str = "(.+)";').Matches[0].Groups[1].Value
cargo build --release --workspace
if ($LASTEXITCODE -ne 0) { throw 'build failed' }

$out = 'target\package'
$app = "$out\football-notes"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $app | Out-Null
# Copy-Item follows the build's DirectML.dll link to the real file.
Copy-Item target\release\football-notes-gui.exe, target\release\football-notes.exe, target\release\DirectML.dll $app
Copy-Item LICENSE "$app\LICENSE.txt"
$fill = { param($text) $text.Replace('{version}', $version).Replace('{models}', $models) }
Set-Content "$app\README.txt" (& $fill (Get-Content -Raw packaging\README.txt))

# Every Rust library in the Windows build, with its licence.
$meta = cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
$used = @{}; foreach ($n in $meta.resolve.nodes) { $used[$n.id] = $true }
$crates = $meta.packages | Where-Object { $used[$_.id] -and -not $_.name.StartsWith('football-notes') } | Sort-Object name, version |
    ForEach-Object { '{0,-40} {1,-14} {2}' -f $_.name, $_.version, $_.license }
Set-Content "$app\THIRD-PARTY-NOTICES.txt" ((& $fill (Get-Content -Raw packaging\THIRD-PARTY-NOTICES.txt)) + ($crates -join "`r`n") + "`r`n")

$zip = "$out\football-notes-$version-windows-x64.zip"
Push-Location $out; tar -a -cf (Split-Path $zip -Leaf) football-notes; Pop-Location
Get-ChildItem $app | Select-Object Name, Length | Format-Table -AutoSize
'{0}  {1:N0} MB  SHA-256 {2}' -f $zip, ((Get-Item $zip).Length / 1MB), (Get-FileHash $zip -Algorithm SHA256).Hash