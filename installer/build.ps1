param(
    [string]$Version,
    [string]$RepoRoot = (Split-Path -Parent $PSScriptRoot),
    [string]$IsccPath = "",
    [switch]$NoBuild,
    [switch]$SkipBackend,
    [switch]$SkipInstaller
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$dist = Join-Path $RepoRoot "dist"
$stage = Join-Path $dist "installer\stage"
$payloadDir = Join-Path $stage "backend\payload"
$payloadCache = Join-Path $RepoRoot "target\airglow-payload-cache"
$helperPackStage = Join-Path $dist "installer\helper-pack"
$lockPath = Join-Path $RepoRoot "crates\airglow-setup\payload.lock.json"
$lock = Get-Content -Raw -LiteralPath $lockPath | ConvertFrom-Json

function Get-InnoCompiler {
    if ($IsccPath) {
        if (-not (Test-Path -LiteralPath $IsccPath)) {
            throw "Specified Inno Setup compiler (-IsccPath) was not found at $IsccPath."
        }
        return (Resolve-Path -LiteralPath $IsccPath).Path
    }
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"),
        (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"),
        (Join-Path $env:ProgramFiles "Inno Setup 6\ISCC.exe"),
        (Get-Command "ISCC.exe" -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Source)
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }
    $candidates = @($candidates)
    if (-not $candidates) {
        throw "Inno Setup 6 (ISCC.exe) was not found. Install it from https://jrsoftware.org/isdl.php or run with -SkipInstaller for a payload-only build."
    }
    return $candidates[0]
}

function Get-NumericVersion([string]$RawVersion) {
    $core = ($RawVersion -split '[-+]', 2)[0]
    $parts = @($core -split '\.' | ForEach-Object {
        if ($_ -notmatch '^\d+$') {
            throw "Version '$RawVersion' does not start with a valid dotted numeric version."
        }
        [int]$_
    })
    if ($parts.Count -lt 2) {
        throw "Version '$RawVersion' must have at least major.minor components."
    }
    while ($parts.Count -lt 4) { $parts += 0 }
    return ($parts[0..3] -join '.')
}

function Get-FileSha256([string]$Path) {
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Assert-AirglowProductVersion([string]$Path, [string]$ExpectedVersion) {
    # The PE string preserves prerelease labels. Inno pads it with trailing spaces.
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo((Get-Item -LiteralPath $Path).FullName)
    $actual = ([string]$info.ProductVersion).TrimEnd(' ')
    if (!$actual -or $actual -cne $ExpectedVersion) {
        throw "ProductVersion mismatch for '$Path'. Expected '$ExpectedVersion', found '$actual'. Rebuild the release binaries before packaging."
    }
}

function Get-Payload([string]$Url, [string]$Asset, [string]$ExpectedSha, [int64]$ExpectedSize) {
    $dest = Join-Path $payloadCache $Asset
    if (Test-Path -LiteralPath $dest) {
        $hash = Get-FileSha256 $dest
        $size = (Get-Item -LiteralPath $dest).Length
        if ($hash -eq $ExpectedSha -and $size -eq $ExpectedSize) {
            Write-Host "  cached $Asset ($ExpectedSize bytes, sha256 verified)"
            return
        }
        Write-Host "  cached $Asset is stale or corrupt; downloading again"
        Remove-Item -LiteralPath $dest -Force
    }
    Write-Host "  downloading $Asset from $Url"
    $part = "$dest.part"
    Invoke-WebRequest -Uri $Url -OutFile $part -UseBasicParsing
    $hash = Get-FileSha256 $part
    $size = (Get-Item -LiteralPath $part).Length
    if ($hash -ne $ExpectedSha) {
        Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue
        throw "SHA-256 mismatch for $Asset`: expected $ExpectedSha, got $hash"
    }
    if ($size -ne $ExpectedSize) {
        Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue
        throw "Size mismatch for $Asset`: expected $ExpectedSize, got $size"
    }
    Move-Item -LiteralPath $part -Destination $dest -Force
}

function Assert-MicrosoftSigned([string]$Path) {
    # The hash pin already fixes the exact file; this also catches a pin that was
    # copied from somewhere other than Microsoft's own download.
    $sig = Get-AuthenticodeSignature -LiteralPath $Path
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notlike '*O=Microsoft Corporation*') {
        throw "$Path is not validly signed by Microsoft (status $($sig.Status))."
    }
    Write-Host "  $(Split-Path -Leaf $Path) is signed by Microsoft"
}

function Compress-ArchiveWithRetry([string]$SourcePath, [string]$DestinationPath) {
    for ($attempt = 0; $attempt -lt 8; $attempt++) {
        if (Test-Path -LiteralPath $DestinationPath) {
            Remove-Item -LiteralPath $DestinationPath -Force -ErrorAction SilentlyContinue
        }
        try {
            Compress-Archive -Path $SourcePath -DestinationPath $DestinationPath -CompressionLevel Optimal -ErrorAction Stop
            return
        } catch {
            if ($attempt -ge 7) { throw }
            Start-Sleep -Milliseconds (300 + 250 * $attempt)
        }
    }
}

. (Join-Path $PSScriptRoot 'packaging.ps1')
$repoAbs = (Resolve-Path -LiteralPath $RepoRoot).Path
$Version = Resolve-AirglowPackageVersion $repoAbs $Version
$guides = @(Get-AirglowPublicGuides $repoAbs)
function Copy-AirglowPublicGuides([string]$Destination) {
    $folder = Join-Path $Destination 'docs'
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    foreach ($guide in $guides) {
        Copy-Item -LiteralPath $guide.FullName -Destination $folder
    }
}
Write-Host "== Airglow $Version build =="
$numericVersion = Get-NumericVersion $Version
if (-not $NoBuild) {
    Write-Host "Building release binaries..."
    Push-Location $repoAbs
    try {
        & cargo build --locked --release -p airglow-ui -p airglow-setup
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    } finally {
        Pop-Location
    }
}

$targetRelease = Join-Path $repoAbs "target\release"
$airglowExe = Join-Path $targetRelease "airglow-ui.exe"
$setupExe = Join-Path $targetRelease "airglow-setup.exe"
if (-not (Test-Path -LiteralPath $airglowExe)) { throw "Missing $airglowExe. Run cargo build --release -p airglow-ui first." }
if (-not (Test-Path -LiteralPath $setupExe)) { throw "Missing $setupExe. Run cargo build --release -p airglow-setup first." }

# Reject stale -NoBuild artifacts before touching the previous package or staging tree.
Assert-AirglowProductVersion $airglowExe $Version
Assert-AirglowProductVersion $setupExe $Version

# Clean the staging folders so removed payloads or licenses cannot linger in a build.
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
if (Test-Path -LiteralPath $helperPackStage) { Remove-Item -LiteralPath $helperPackStage -Recurse -Force }
if (-not $SkipBackend) {
    New-Item -ItemType Directory -Force -Path $payloadDir | Out-Null
    New-Item -ItemType Directory -Force -Path $payloadCache | Out-Null
}
New-Item -ItemType Directory -Force -Path $stage | Out-Null
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$straySetupInDist = Join-Path $dist "AirglowSetup.exe"
if (Test-Path -LiteralPath $straySetupInDist) { Remove-Item -LiteralPath $straySetupInDist -Force }

Write-Host "Copying Airglow files..."
$licenseSource = Join-Path $repoAbs "LICENSE"
if (-not (Test-Path -LiteralPath $licenseSource)) { throw "Missing LICENSE; it is shipped with every release build." }
$noticeSource = Join-Path $repoAbs "THIRD_PARTY_NOTICES.md"
if (-not (Test-Path -LiteralPath $noticeSource)) { throw "Missing THIRD_PARTY_NOTICES.md; it is shipped with every release build." }
$fullInstallDoc = Join-Path $repoAbs "docs\FULL_INSTALL.md"
if (-not (Test-Path -LiteralPath $fullInstallDoc)) { throw "Missing docs\FULL_INSTALL.md; it is shipped with every release build." }
$licensesSource = Join-Path $repoAbs "licenses"
if (-not (Test-Path -LiteralPath $licensesSource)) { throw "Missing licenses\; third-party license texts are required for every release build." }

Copy-Item -LiteralPath $airglowExe -Destination (Join-Path $dist "Airglow.exe") -Force
Copy-Item -LiteralPath $airglowExe -Destination (Join-Path $stage "Airglow.exe") -Force
Copy-Item -LiteralPath $setupExe -Destination (Join-Path $stage "AirglowSetup.exe") -Force
Copy-Item -LiteralPath (Join-Path $repoAbs "airglow.ico") -Destination (Join-Path $stage "airglow.ico") -Force
Copy-Item -LiteralPath (Join-Path $repoAbs "README.md") -Destination (Join-Path $stage "README.md") -Force
Copy-Item -LiteralPath $licenseSource -Destination (Join-Path $stage "LICENSE") -Force
Copy-Item -LiteralPath $noticeSource -Destination (Join-Path $stage "THIRD_PARTY_NOTICES.md") -Force
Copy-Item -LiteralPath $fullInstallDoc -Destination (Join-Path $stage "FULL_INSTALL.md") -Force
Copy-AirglowPublicGuides $stage
Copy-Item -LiteralPath $licensesSource -Destination (Join-Path $stage "licenses") -Recurse -Force

$helperZip = $null
if (-not $SkipBackend) {
    Write-Host "Fetching and verifying bundled payloads..."
    Get-Payload -Url $lock.lhm.url -Asset $lock.lhm.asset -ExpectedSha $lock.lhm.sha256 -ExpectedSize $lock.lhm.size
    Get-Payload -Url $lock.openrgb.url -Asset $lock.openrgb.asset -ExpectedSha $lock.openrgb.sha256 -ExpectedSize $lock.openrgb.size
    Get-Payload -Url $lock.pawnio.url -Asset $lock.pawnio.asset -ExpectedSha $lock.pawnio.sha256 -ExpectedSize $lock.pawnio.size
    Get-Payload -Url $lock.vcredist.url -Asset $lock.vcredist.asset -ExpectedSha $lock.vcredist.sha256 -ExpectedSize $lock.vcredist.size
    Assert-MicrosoftSigned (Join-Path $payloadCache $lock.vcredist.asset)
    $payloadAssets = @($lock.lhm.asset, $lock.openrgb.asset, $lock.pawnio.asset, $lock.vcredist.asset)
    foreach ($asset in $payloadAssets) {
        Copy-Item -LiteralPath (Join-Path $payloadCache $asset) -Destination (Join-Path $payloadDir $asset) -Force
    }
    $payloadLockCopy = Join-Path $payloadDir "payload.lock.json"
    Copy-Item -LiteralPath $lockPath -Destination $payloadLockCopy -Force

    Write-Host "Building helper pack..."
    New-Item -ItemType Directory -Force -Path $helperPackStage | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $helperPackStage "payload") | Out-Null
    Copy-Item -LiteralPath $setupExe -Destination (Join-Path $helperPackStage "AirglowSetup.exe") -Force
    Copy-Item -LiteralPath $licenseSource -Destination (Join-Path $helperPackStage "LICENSE") -Force
    Copy-Item -LiteralPath $noticeSource -Destination (Join-Path $helperPackStage "THIRD_PARTY_NOTICES.md") -Force
    Copy-Item -LiteralPath $licensesSource -Destination (Join-Path $helperPackStage "licenses") -Recurse -Force
    Copy-Item -LiteralPath $fullInstallDoc -Destination (Join-Path $helperPackStage "FULL_INSTALL.md") -Force
    Copy-AirglowPublicGuides $helperPackStage
    foreach ($asset in $payloadAssets) {
        Copy-Item -LiteralPath (Join-Path $payloadDir $asset) -Destination (Join-Path $helperPackStage "payload\$asset") -Force
    }
    $helperZip = Join-Path $dist "Airglow-Helper-windows-x64.zip"
    Compress-ArchiveWithRetry (Join-Path $helperPackStage "*") $helperZip
} else {
    $staleHelperZip = Join-Path $dist "Airglow-Helper-windows-x64.zip"
    if (Test-Path -LiteralPath $staleHelperZip) { Remove-Item -LiteralPath $staleHelperZip -Force }
    Write-Host "Skipping bundled payload download and helper pack build (-SkipBackend)."
}

Write-Host "Building portable zip..."
$portableStage = Join-Path $dist "installer\portable"
if (Test-Path -LiteralPath $portableStage) { Remove-Item -LiteralPath $portableStage -Recurse -Force }
New-Item -ItemType Directory -Force -Path $portableStage | Out-Null
Copy-Item -LiteralPath (Join-Path $dist "Airglow.exe") -Destination (Join-Path $portableStage "Airglow.exe") -Force
Copy-Item -LiteralPath (Join-Path $repoAbs "installer\Preview.cmd") -Destination (Join-Path $portableStage "Preview.cmd") -Force
Copy-Item -LiteralPath (Join-Path $repoAbs "airglow.ico") -Destination (Join-Path $portableStage "airglow.ico") -Force
Copy-Item -LiteralPath (Join-Path $repoAbs "README.md") -Destination (Join-Path $portableStage "README.md") -Force
Copy-Item -LiteralPath $licenseSource -Destination (Join-Path $portableStage "LICENSE") -Force
Copy-Item -LiteralPath $noticeSource -Destination (Join-Path $portableStage "THIRD_PARTY_NOTICES.md") -Force
Copy-Item -LiteralPath $licensesSource -Destination (Join-Path $portableStage "licenses") -Recurse -Force
Copy-Item -LiteralPath $fullInstallDoc -Destination (Join-Path $portableStage "FULL_INSTALL.md") -Force
Copy-AirglowPublicGuides $portableStage
$portableZip = Join-Path $dist "Airglow-$Version-windows-x64-portable.zip"
Compress-ArchiveWithRetry (Join-Path $portableStage "*") $portableZip

$installerPath = $null
$installerAliasPath = $null
if (-not $SkipInstaller) {
    Write-Host "Building Inno Setup installer..."
    $iscc = Get-InnoCompiler
    Write-Host "  using ISCC: $iscc"
    $outDir = Join-Path $dist "installer\output"
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null
    $isccArgs = @(
        "/DAppVersion=$Version",
        "/DNumericVersion=$numericVersion",
        "/DStageDir=$stage",
        "/O$outDir",
        (Join-Path $PSScriptRoot "Airglow.iss")
    )
    if ($SkipBackend) {
        $isccArgs = @("/DNoBackend=1") + $isccArgs
    }
    & $iscc @isccArgs
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }
    $builtInstaller = Join-Path $outDir "Airglow-Setup-$Version-windows-x64.exe"
    if (-not (Test-Path -LiteralPath $builtInstaller)) { throw "Installer was not produced at $builtInstaller" }
    Assert-AirglowProductVersion $builtInstaller $Version
    $installerPath = Join-Path $dist "Airglow-Setup-$Version-windows-x64.exe"
    $installerAliasPath = Join-Path $dist "Airglow-Setup-windows-x64.exe"
    Copy-Item -LiteralPath $builtInstaller -Destination $installerPath -Force
    Copy-Item -LiteralPath $builtInstaller -Destination $installerAliasPath -Force
}

Write-Host "Writing SHA256SUMS.txt..."
$sums = @()
$sums += "$(Get-FileSha256 (Join-Path $dist 'Airglow.exe'))  Airglow.exe"
if ($helperZip) {
    $sums += "$(Get-FileSha256 $helperZip)  Airglow-Helper-windows-x64.zip"
}
$sums += "$(Get-FileSha256 $portableZip)  Airglow-$Version-windows-x64-portable.zip"
if ($installerPath) {
    $sums += "$(Get-FileSha256 $installerPath)  Airglow-Setup-$Version-windows-x64.exe"
    $sums += "$(Get-FileSha256 $installerAliasPath)  Airglow-Setup-windows-x64.exe"
}
$sumsPath = Join-Path $dist "SHA256SUMS.txt"
$sumsTmp = "$sumsPath.tmp"
$sums | Set-Content -LiteralPath $sumsTmp -Encoding ascii
$moved = $false
for ($attempt = 0; $attempt -lt 10; $attempt++) {
    try {
        Move-Item -LiteralPath $sumsTmp -Destination $sumsPath -Force -ErrorAction Stop
        $moved = $true
        break
    } catch {
        Start-Sleep -Milliseconds (200 + 150 * $attempt)
    }
}
if (-not $moved) {
    Remove-Item -LiteralPath $sumsTmp -Force -ErrorAction SilentlyContinue
    throw "Could not replace $sumsPath (it is in use by another process)."
}

Write-Host ""
Write-Host "Artifacts:"
Get-ChildItem -LiteralPath $dist -File | Sort-Object Name | Format-Table Name, Length -AutoSize
if ($installerPath) {
    Write-Host "Installer: $installerPath"
    Write-Host "Installer alias: $installerAliasPath"
}
if ($SkipBackend) {
    Write-Host "NOTE: -SkipBackend was used; the installer skips the elevated backend step (for local installer smoke tests)."
}
