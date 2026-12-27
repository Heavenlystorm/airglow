# Run only against the Windows installer built from this checkout. This checks
# the compressed file contents without entering the wizard or running any payload.
[CmdletBinding()]
param(
    [ValidatePattern('^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?$')]
    [string]$Version
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'packaging.ps1')
$Version = Resolve-AirglowPackageVersion $repo $Version
$dist = Join-Path $repo 'dist'
$installerName = "Airglow-Setup-$Version-windows-x64.exe"
$installer = Get-Item -LiteralPath (Join-Path $dist $installerName)
if ($installer.VersionInfo.ProductVersion.Trim() -cne $Version) { throw 'Unexpected installer version' }
$hash = (Get-FileHash -LiteralPath $installer.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
if ("$hash  $installerName" -cnotin (Get-Content -LiteralPath (Join-Path $dist 'SHA256SUMS.txt'))) {
    throw 'The local installer does not match the output manifest'
}
$lockFile = Join-Path $repo 'crates\airglow-setup\payload.lock.json'
$pins = Get-Content -LiteralPath $lockFile -Raw | ConvertFrom-Json
$expected = @{
    'Airglow.exe' = (Get-FileHash -LiteralPath (Join-Path $repo 'target\release\airglow-ui.exe')).Hash
    'AirglowSetup.exe' = (Get-FileHash -LiteralPath (Join-Path $repo 'target\release\airglow-setup.exe')).Hash
    'backend\payload\payload.lock.json' = (Get-FileHash -LiteralPath $lockFile).Hash
}
foreach ($component in @($pins.lhm, $pins.openrgb, $pins.pawnio, $pins.vcredist)) {
    $expected.Add("backend\payload\$($component.asset)", $component.sha256)
}
$work = Join-Path $repo ('target\bundle-test\' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$log = Join-Path $work 'verify.log'
# Keep the independent dry-run guard and omit installation switches. Even an
# unexpected version must never start a silent installation from this test.
$process = Start-Process -FilePath $installer.FullName -WindowStyle Hidden -PassThru -WorkingDirectory $work -ArgumentList @(
    '/SP-', '/VERIFYBUNDLE', '/DRY-RUN', '/NORESTART', "/LOG=""$log"""
)
if (!$process.WaitForExit(90000)) { throw "Bundle check timed out, see $log" }
$lines = Get-Content -LiteralPath $log
foreach ($line in $lines) {
    if ($line -match 'AIRGLOW-BUNDLE-ERROR') { throw $line }
    if ($line -match 'AIRGLOW-SHA256 ([a-fA-F0-9]{64})  (.+)$') {
        $digest = $Matches[1]
        $name = $Matches[2]
        if (!$expected.ContainsKey($name) -or $expected[$name] -ne $digest) {
            throw "Unexpected or incorrect installer payload $name"
        }
        $expected.Remove($name)
        Write-Output "PASS embedded $name"
    }
}
if ($expected.Count -or !($lines -match 'AIRGLOW-BUNDLE-COMPLETE')) {
    throw "Incomplete installer check ($($process.ExitCode)), see $log"
}
Write-Output 'PASS all seven embedded files match the release binaries and payload lock'
