# Verify a full installer/build.ps1 output without launching or extracting anything.
[CmdletBinding()]
param(
    [ValidatePattern('^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?$')]
    [string]$Version,
    [string]$Dist = (Join-Path (Split-Path -Parent $PSScriptRoot) 'dist')
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'packaging.ps1')
$Version = Resolve-AirglowPackageVersion $repo $Version

function Assert-AirglowProductVersion([string]$Path, [string]$ExpectedVersion) {
    # The PE string preserves prerelease labels. Inno pads it with trailing spaces.
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo((Get-Item -LiteralPath $Path).FullName)
    $actual = ([string]$info.ProductVersion).TrimEnd(' ')
    if (!$actual -or $actual -cne $ExpectedVersion) {
        throw "ProductVersion mismatch for '$Path'. Expected '$ExpectedVersion', found '$actual'. Rebuild the release binaries before packaging."
    }
}

function Get-ExpectedFile([string]$RelativePath) {
    $file = Get-Item -LiteralPath (Join-Path $repo $RelativePath)
    if (!$file.Length) { throw "Empty package source $RelativePath" }
    # The ZIP's EXEs must match these version-checked source binaries byte for byte.
    if ($file.Extension -eq '.exe') { Assert-AirglowProductVersion $file.FullName $Version }
    return @{
        size = $file.Length
        sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    }
}

function Test-PackageZip([string]$Name, [hashtable]$Expected) {
    $remaining = $Expected.Clone()
    $zip = [IO.Compression.ZipFile]::OpenRead((Join-Path $Dist $Name))
    try {
        foreach ($entry in $zip.Entries) {
            $key = $entry.FullName.Replace('\', '/')
            if (!$remaining.ContainsKey($key)) { throw "Unexpected or duplicate entry $key in $Name" }
            $reference = $remaining[$key]
            if ($entry.Length -ne $reference.size) { throw "Incorrect length for $key in $Name" }
            $stream = $entry.Open()
            try { $digest = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
            finally { $stream.Dispose() }
            if ($digest -ne $reference.sha256) { throw "Content mismatch for $key in $Name" }
            $remaining.Remove($key)
        }
        if ($remaining.Count) { throw "Missing files in $Name - $($remaining.Keys -join ', ')" }
        Write-Output "PASS $Name includes all $($Expected.Count) expected files"
    } finally { $zip.Dispose() }
}

$installer = "Airglow-Setup-$Version-windows-x64.exe"
$aliasName = 'Airglow-Setup-windows-x64.exe'
$portableName = "Airglow-$Version-windows-x64-portable.zip"
$helperName = 'Airglow-Helper-windows-x64.zip'
$required = @('Airglow.exe', $portableName, $helperName, $installer, $aliasName)
$hashes = @{}
foreach ($line in Get-Content -LiteralPath (Join-Path $Dist 'SHA256SUMS.txt')) {
    if ($line -notmatch '^([a-f0-9]{64})  ([a-z0-9.+-]+)$') { throw "Invalid checksum line $line" }
    $name = $Matches[2]
    if ($name -cnotin $required -or $hashes.ContainsKey($name)) { throw "Unexpected or repeated checksum for $name" }
    $hashes[$name] = $Matches[1]
}
foreach ($name in $required) {
    $file = Get-Item -LiteralPath (Join-Path $Dist $name)
    if ($file.Extension -eq '.exe') { Assert-AirglowProductVersion $file.FullName $Version }
    if (!$file.Length -or (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ne $hashes[$name]) {
        throw "Missing or incorrect checksum for $name"
    }
    Write-Output "PASS $name  $($hashes[$name])"
}
if ($hashes[$installer] -ne $hashes[$aliasName]) { throw 'Installer aliases differ' }
$app = Get-ExpectedFile 'target/release/airglow-ui.exe'
if ($hashes['Airglow.exe'] -ne $app.sha256) { throw 'Airglow.exe differs from the release build' }

$common = @{
    'FULL_INSTALL.md' = Get-ExpectedFile 'docs/FULL_INSTALL.md'
    'THIRD_PARTY_NOTICES.md' = Get-ExpectedFile 'THIRD_PARTY_NOTICES.md'
    'LICENSE' = Get-ExpectedFile 'LICENSE'
}
foreach ($guide in (Get-AirglowPublicGuides $repo)) {
    $relative = "docs/$($guide.Name)"
    $common[$relative] = Get-ExpectedFile $relative
}
foreach ($license in Get-ChildItem -LiteralPath (Join-Path $repo 'licenses') -Recurse -File) {
    $relative = [IO.Path]::GetRelativePath($repo, $license.FullName).Replace('\', '/')
    $common[$relative] = Get-ExpectedFile $relative
}
$portable = $common.Clone()
$portable['Airglow.exe'] = $app
$portable['Preview.cmd'] = Get-ExpectedFile 'installer/Preview.cmd'
$portable['airglow.ico'] = Get-ExpectedFile 'airglow.ico'
$portable['README.md'] = Get-ExpectedFile 'README.md'
Test-PackageZip $portableName $portable

$helper = $common.Clone()
$helper['AirglowSetup.exe'] = Get-ExpectedFile 'target/release/airglow-setup.exe'
$lock = Get-Content -LiteralPath (Join-Path $repo 'crates/airglow-setup/payload.lock.json') -Raw | ConvertFrom-Json
foreach ($component in @($lock.lhm, $lock.openrgb, $lock.pawnio, $lock.vcredist)) {
    $helper["payload/$($component.asset)"] = $component
}
Test-PackageZip $helperName $helper
