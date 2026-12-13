# Builds the Windows release: dist\TX-RZ50-<version>-x64.msi and
# dist\TX-RZ50-<version>-x64-portable.zip. Needs the WiX Toolset v5 with its UI and
# Util extensions:
#   dotnet tool install --global wix --version 5.0.2
#   wix extension add -g WixToolset.UI.wixext/5.0.2 WixToolset.Util.wixext/5.0.2
param([switch]$NoBuild)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
Set-Location $root

$version = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).packages |
    Where-Object name -eq "tx-rz50" | Select-Object -ExpandProperty version
if (-not $NoBuild) {
    cargo build --release -p tx-rz50 -p rz50
    if ($LASTEXITCODE) { throw "cargo build failed" }
}
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$bin = "$target\release"
$dist = "$root\dist"
New-Item -ItemType Directory -Force $dist | Out-Null

# Portable: the programs and the notices in one folder.
$name = "TX-RZ50-$version-x64"
$stage = "$dist\$name-portable"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$stage\licenses" | Out-Null
Copy-Item "$bin\tx-rz50.exe", "$bin\rz50.exe", README.md $stage
Copy-Item LICENSE-MIT, LICENSE-APACHE, THIRD-PARTY-NOTICES.md, app\ui\fonts\OFL-*.txt, data\eiscp-commands.LICENSE "$stage\licenses"
Compress-Archive -Path "$stage\*" -DestinationPath "$dist\$name-portable.zip" -Force
Remove-Item -Recurse -Force $stage

# Future code signing: sign $bin\tx-rz50.exe here, and the .msi below.

wix build packaging\windows\tx-rz50.wxs -arch x64 `
    -ext WixToolset.UI.wixext -ext WixToolset.Util.wixext `
    -d Version=$version -d Bin=$bin -d Root=$root -d Assets="$root\assets" `
    -culture fr-FR -o "$dist\$name.msi"
if ($LASTEXITCODE) { throw "wix build failed" }
Remove-Item "$dist\$name.wixpdb" -ErrorAction SilentlyContinue
Get-ChildItem $dist | Select-Object Name, Length
