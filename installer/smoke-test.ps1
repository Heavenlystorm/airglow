# Installs the built Airglow installer silently, checks what it set up, uninstalls it and
# checks that everything was removed or restored. Runs on a disposable GitHub Actions
# Windows runner (administrator, UAC off). Do not run it on a PC you use: it installs
# PawnIO and the managed backend and adds fake LibreHardwareMonitor/OpenRGB autostarts.
#
# Hosted runners have no interactive desktop, so sign-in tasks cannot show tray apps
# there. Port availability is informational. A running managed OpenRGB child
# must have a protected, readable receipt matching its process generation.

param(
    [Parameter(Mandatory = $true)][string]$Installer,
    [string]$WorkDir = (Join-Path ([IO.Path]::GetTempPath()) "airglow-smoke")
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

if ($env:GITHUB_ACTIONS -cne "true" -or $env:RUNNER_ENVIRONMENT -cne "github-hosted" -or $env:RUNNER_OS -cne "Windows") {
    throw "This destructive installer test requires a disposable GitHub-hosted Windows runner."
}

$failures = New-Object System.Collections.Generic.List[string]
function Check([bool]$Condition, [string]$What) {
    if ($Condition) {
        Write-Host "  ok    $What"
    } else {
        Write-Host "  FAIL  $What"
        $failures.Add($What)
    }
}
function Note([string]$What) { Write-Host "  note  $What" }

function Test-AirglowProfilePermissions {
    param([Security.AccessControl.FileSystemSecurity]$Acl)
    # Compare SIDs so the checks work on localized installations too.
    $administrators = @('S-1-5-18', 'S-1-5-32-544')
    $sidType = [Security.Principal.SecurityIdentifier]
    if (!$Acl.AreAccessRulesProtected -or $Acl.GetOwner($sidType).Value -notin $administrators) {
        return $false
    }
    $userAccess = 0
    foreach ($rule in $Acl.GetAccessRules($true, $true, $sidType)) {
        if ($rule.IsInherited -or $rule.AccessControlType -ne 'Allow') { return $false }
        $sid = $rule.IdentityReference.Value
        if ($sid -in $administrators) { continue }
        # FILE_GENERIC_READ | FILE_GENERIC_EXECUTE is the maximum for Users.
        $mask = [int]$rule.FileSystemRights
        if ($sid -ne 'S-1-5-32-545' -or ($mask -band (-bnot 0x1200a9)) -ne 0) { return $false }
        if (($rule.PropagationFlags -band [Security.AccessControl.PropagationFlags]::InheritOnly) -eq 0) {
            $userAccess = $userAccess -bor $mask
        }
    }
    return ($userAccess -band 0x120089) -eq 0x120089
}

function Test-AirglowSessionRecord {
    param([byte[]]$Bytes, [uint32]$ServerId, [long]$Birth)
    if (!$ServerId -or $Birth -le 0 -or !$Bytes -or $Bytes.Length -gt 128) { return $false }
    # Match the exact bytes emitted by openrgb/server.rs, including its lone LF.
    $expected = "airglow-openrgb-profile-v1 $ServerId $Birth`n"
    return [string]::Equals([Text.Encoding]::ASCII.GetString($Bytes), $expected, [StringComparison]::Ordinal)
}

function Confirm-AirglowOpenRgbSession {
    param([string]$Backend, [bool]$SdkAccepted)
    $profile = Join-Path $Backend 'OpenRGBProfile'
    $expected = Join-Path $Backend 'OpenRGB\OpenRGB.exe'
    foreach ($path in @($profile, (Join-Path $profile 'OpenRGB'))) {
        Check (Test-AirglowProfilePermissions (Get-Acl -LiteralPath $path)) "private profile permissions on $path"
    }
    $children = @(Get-Process -Name OpenRGB -ErrorAction SilentlyContinue |
        Where-Object { !$_.HasExited -and $_.Path -eq $expected })
    if ($children.Count -eq 0 -and !$SdkAccepted) {
        Note "no managed server running on this runner, skipping the child receipt check"
        return
    }
    Check ($children.Count -eq 1) "one managed OpenRGB process is running"
    if ($children.Count -ne 1) { return }
    $child = $children[0]
    $receipt = Join-Path $profile 'AirglowOpenRGB.session'
    $file = Get-Item -LiteralPath $receipt -ErrorAction SilentlyContinue
    $regular = $null -ne $file -and !$file.PSIsContainer -and !$file.LinkType -and
        !($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -and $file.Length -le 128
    Check $regular "managed OpenRGB has a regular session receipt"
    if (!$regular) { return }
    Check (Test-AirglowProfilePermissions (Get-Acl -LiteralPath $receipt)) "receipt gives Users read access without write access"
    # Process.StartTime retains the full Windows FILETIME precision.
    $birth = $child.StartTime.ToFileTimeUtc()
    $valid = Test-AirglowSessionRecord ([IO.File]::ReadAllBytes($receipt)) $child.Id $birth
    Check $valid "receipt matches both the managed OpenRGB PID and creation time"
}

# Phase 2 removes unins000.exe before flushing the result to the log. When the
# process exits too quickly to capture its handle, wait for the actual result.
function Wait-UninstallSuccess([string]$LogPath, [datetime]$Deadline) {
    do {
        $log = Get-Content -Raw -LiteralPath $LogPath -ErrorAction SilentlyContinue
        if ($log -match 'Uninstallation process succeeded') { return $true }
        if ($log -match 'Uninstallation process failed|Log closed\.') { return $false }
        Start-Sleep -Milliseconds 100
    } while ((Get-Date) -lt $Deadline)
    return $false
}

function Get-ApprovedBytes([string]$Key, [string]$Name) {
    $item = Get-ItemProperty -LiteralPath $Key -Name $Name -ErrorAction SilentlyContinue
    if ($null -eq $item) { return $null }
    return [byte[]]$item.$Name
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$isAdmin = (New-Object Security.Principal.WindowsPrincipal $identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) { throw "The smoke test needs an elevated shell (it is meant for CI runners)." }
if (-not (Test-Path -LiteralPath $Installer)) { throw "Installer not found: $Installer" }
$Installer = (Resolve-Path -LiteralPath $Installer).Path

# Never recursively delete a caller-supplied path. Each smoke run owns its logs.
if (Test-Path -LiteralPath $WorkDir) {
    if (Get-ChildItem -LiteralPath $WorkDir -Force | Select-Object -First 1) {
        throw "The smoke-test log directory must be empty: $WorkDir"
    }
}
$appDir = Join-Path $env:LOCALAPPDATA "Programs\Airglow"
$backendRoot = Join-Path $env:ProgramFiles "Airglow"
$manifestPath = Join-Path $backendRoot "Backend\backend.json"
$userDir = Join-Path $env:LOCALAPPDATA "Airglow"
$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Airglow"
$runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$approvedRun = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
$approvedStartup = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder"
$startupDir = [Environment]::GetFolderPath("Startup")
if (-not $startupDir) { $startupDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Startup" }
$startupLink = Join-Path $startupDir "OpenRGB.lnk"
$fakeDir = Join-Path $WorkDir "other-copies"
$installLog = Join-Path $WorkDir "install.log"
$upgradeLog = Join-Path $WorkDir "upgrade.log"
$uninstallLog = Join-Path $WorkDir "uninstall.log"

# Check every fixture before entering the cleanup block. A registry value with
# empty data still belongs to the existing profile.
foreach ($path in @($appDir, $backendRoot, $userDir, $startMenu, $startupLink)) {
    if (Test-Path -LiteralPath $path) { throw "Smoke test refuses to overwrite $path" }
}
foreach ($key in @($runKey, $approvedRun, $approvedStartup)) {
    if (Test-Path -LiteralPath $key) {
        foreach ($name in (Get-Item -LiteralPath $key).GetValueNames()) {
            if ($name -in @("Airglow", "OpenRGB", "OpenRGB.lnk")) {
                throw "Smoke test refuses to overwrite $key\$name"
            }
        }
    }
}
foreach ($task in (Get-ScheduledTask -ErrorAction Stop)) {
    if ($task.TaskName -in @("LibreHardwareMonitor", "Airglow Sensors", "Airglow OpenRGB")) {
        throw "Smoke test found an existing task named '$($task.TaskName)'"
    }
}

New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
$createdTask = $createdRun = $createdLink = $false
try {
    Write-Host "== Fake autostarts for other copies of LibreHardwareMonitor and OpenRGB =="
    New-Item -ItemType Directory -Force -Path $fakeDir | Out-Null
    $fakeLhm = Join-Path $fakeDir "LibreHardwareMonitor.exe"
    $fakeOrgb = Join-Path $fakeDir "OpenRGB.exe"
    Copy-Item -LiteralPath (Join-Path $env:SystemRoot "System32\whoami.exe") -Destination $fakeLhm
    Copy-Item -LiteralPath (Join-Path $env:SystemRoot "System32\whoami.exe") -Destination $fakeOrgb
    $action = New-ScheduledTaskAction -Execute $fakeLhm
    $trigger = New-ScheduledTaskTrigger -AtLogOn
    Register-ScheduledTask -TaskName "LibreHardwareMonitor" -Action $action -Trigger $trigger | Out-Null
    $createdTask = $true
    # A fresh runner profile may have neither the Run key nor a Startup folder yet.
    if (-not (Test-Path -LiteralPath $runKey)) { New-Item -Path $runKey -Force | Out-Null }
    New-Item -ItemType Directory -Force -Path $startupDir | Out-Null
    New-ItemProperty -Path $runKey -Name "OpenRGB" -Value "`"$fakeOrgb`" --startminimized" -PropertyType String | Out-Null
    $createdRun = $true
    $shell = New-Object -ComObject WScript.Shell
    $fakeLink = Join-Path $fakeDir "OpenRGB.lnk"
    $lnk = $shell.CreateShortcut($fakeLink)
    $lnk.TargetPath = $fakeOrgb
    $lnk.Save()
    [IO.File]::Copy($fakeLink, $startupLink, $false)
    $createdLink = $true

    Write-Host "== Silent install =="
    # The runner already has the Visual C++ runtime; make the helper run the bundled
    # redistributable anyway so its exit-code handling is exercised.
    # Wait only for Inno. A direct fallback launch can leave long-running
    # backend descendants that Start-Process -Wait would also wait for.
    $previousForce = $env:AIRGLOW_SETUP_FORCE_VCREDIST
    try {
        $env:AIRGLOW_SETUP_FORCE_VCREDIST = "1"
        $p = Start-Process -FilePath $Installer -ArgumentList @(
            "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/RESTARTEXITCODE=3010", "/LOG=`"$installLog`""
        ) -PassThru
    } finally {
        $env:AIRGLOW_SETUP_FORCE_VCREDIST = $previousForce
    }
    if (-not $p.WaitForExit(600000)) { throw "Installer timed out after 10 minutes. See $installLog" }
    Check ($p.ExitCode -eq 0 -or $p.ExitCode -eq 3010) "installer exit code is 0 or 3010 (got $($p.ExitCode))"
    $rebootPending = $p.ExitCode -eq 3010

    Write-Host "== What the install set up =="
    foreach ($file in @("Airglow.exe", "AirglowSetup.exe", "unins000.exe", "backend\payload\vc_redist.x64.exe")) {
        Check (Test-Path -LiteralPath (Join-Path $appDir $file)) "$file is installed"
    }
    # A new user receives only the installer. Verify the four payloads inside
    # that install independently of any helper archive or builder cache.
    $pinsPath = Join-Path (Split-Path -Parent $PSScriptRoot) "crates\airglow-setup\payload.lock.json"
    $pins = Get-Content -LiteralPath $pinsPath -Raw | ConvertFrom-Json
    $installedPayload = Join-Path $appDir "backend\payload"
    foreach ($pin in @($pins.lhm, $pins.openrgb, $pins.pawnio, $pins.vcredist)) {
        $payloadFile = Get-Item -LiteralPath (Join-Path $installedPayload $pin.asset)
        Check ($payloadFile.Length -eq $pin.size) "$($pin.asset) has the expected size"
        $payloadHash = (Get-FileHash -LiteralPath $payloadFile.FullName -Algorithm SHA256).Hash
        Check ($payloadHash -eq $pin.sha256) "$($pin.asset) matches the pinned SHA-256"
    }
    Check (Test-Path -LiteralPath $startMenu) "Start Menu folder exists"
    . (Join-Path $PSScriptRoot 'packaging.ps1')
    $guideFiles = @(Get-AirglowPublicGuides (Split-Path -Parent $PSScriptRoot))
    $guideDir = Join-Path $appDir 'docs'
    $installedGuides = @(Get-ChildItem -LiteralPath $guideDir -Recurse -Force -File)
    Check ($installedGuides.Count -eq $guideFiles.Count) "only the public guides are installed in docs"
    foreach ($guide in $guideFiles) {
        $sourceHash = (Get-FileHash -LiteralPath $guide.FullName -Algorithm SHA256).Hash
        $installedHash = (Get-FileHash -LiteralPath (Join-Path $guideDir $guide.Name) -Algorithm SHA256).Hash
        Check ($sourceHash -eq $installedHash) "$($guide.Name) matches its public source"
    }
    $previewLink = Join-Path $startMenu "Airglow Preview.lnk"
    Check (Test-Path -LiteralPath $previewLink) "Preview shortcut exists"
    if (Test-Path -LiteralPath $previewLink) {
        $preview = $shell.CreateShortcut($previewLink)
        Check ($preview.TargetPath -eq (Join-Path $appDir "Airglow.exe") -and $preview.Arguments -eq "--preview") "Preview shortcut launches the isolated profile"
    }
    Check ($null -ne (Get-ScheduledTask -TaskName "Airglow Sensors" -ErrorAction SilentlyContinue)) "task 'Airglow Sensors' is registered"
    Check (Test-Path -LiteralPath $manifestPath) "backend.json exists"
    $manifest = if (Test-Path -LiteralPath $manifestPath) { Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json } else { $null }
    Check ($manifest.openrgb_session_required -is [bool] -and $manifest.openrgb_session_required) "new launcher requires a protected session receipt"
    Check ($null -eq $manifest.legacy_openrgb_helper_version) "fresh setup has no legacy launcher exception"
    $resultPath = Join-Path $userDir "setup-result.json"
    $result = if (Test-Path -LiteralPath $resultPath) { Get-Content -Raw -LiteralPath $resultPath | ConvertFrom-Json } else { $null }
    Check ($null -ne $result -and $result.ok) "setup-result.json reports success"
    if ($null -ne $result) {
        Write-Host "  setup message: $($result.message)"
        foreach ($w in $result.warnings) { Write-Host "  setup note: $w" }
    }

    $setupLog = Join-Path $userDir "setup.log"
    $logText = if (Test-Path -LiteralPath $setupLog) { Get-Content -Raw -LiteralPath $setupLog } else { "" }
    # A busy Windows Installer (1618) is retried. Only the final attempt and
    # the subsequent DLL check describe what is available after setup.
    $vcAttempts = [regex]::Matches($logText, "Visual C\+\+ runtime setup exited with code (-?\d+)")
    Check ($vcAttempts.Count -gt 0) "bundled Visual C++ runtime installer ran"
    $vcCode = $null
    $vcMissing = $false
    if ($vcAttempts.Count -gt 0) {
        $lastAttempt = $vcAttempts[$vcAttempts.Count - 1]
        $vcCode = [int]$lastAttempt.Groups[1].Value
        Check ($vcCode -in @(0, 1638, 350, 3010, 1641)) "Visual C++ runtime installer reported expected code (code $vcCode)"
        $afterSetup = $logText.Substring($lastAttempt.Index + $lastAttempt.Length)
        $vcPresent = $afterSetup -match "Visual C\+\+ runtime [0-9.]+ is present"
        $vcMissing = $afterSetup -match "Visual C\+\+ runtime [0-9.]+ or newer is missing"
        if ($vcCode -in @(350, 3010, 1641)) {
            Check ($rebootPending -and $result.reboot_required -and $result.exit_code -eq 3010) "installer and helper report the required restart"
            Check ($vcPresent -or $vcMissing) "runtime DLLs were checked after the restart request"
        } else {
            Check $vcPresent "Visual C++ runtime check passes after setup"
        }
    }
    $rgbTask = Get-ScheduledTask -TaskName "Airglow OpenRGB" -ErrorAction SilentlyContinue
    $launcher = Join-Path $backendRoot "Backend\OpenRGB\AirglowOpenRGB.exe"
    if ($vcCode -eq 350 -and $vcMissing) {
        # A blocked prerequisite requires a second setup pass. A successful
        # 3010/1641 install can already register the next sign-in task.
        Check ($null -eq $rgbTask -and $result.resume_after_restart) "blocked runtime defers the OpenRGB task until setup resumes"
    } else {
        Check ($null -ne $rgbTask) "task 'Airglow OpenRGB' is registered"
        Check ($null -ne $rgbTask -and $rgbTask.Actions[0].Execute.Trim('"') -eq $launcher) "task starts only the managed launcher"
    }
    Check (Test-Path -LiteralPath $launcher -PathType Leaf) "private OpenRGB launcher is installed"
    $profilePath = Join-Path $backendRoot "Backend\OpenRGBProfile\OpenRGB\OpenRGB.json"
    # OpenRGB lists separate detector names that can differ only by case,
    # such as "GAMING OC" and "Gaming OC". Preserve both keys.
    $profileJson = Get-Content -Raw -LiteralPath $profilePath | ConvertFrom-Json -AsHashtable
    Check ($profileJson.Server.default_host -eq '127.0.0.1') "private server listens on loopback"
    Check ($profileJson.Detectors.detectors.'NZXT RGB & Fan Controller 2024' -eq $false) "native controller does not get a second driver"
    Check ($profileJson.Detectors.detectors.'ASUS Aura Motherboard' -eq $false) "native Aura lighting stays with Airglow"
    $vcLogPath = Join-Path $userDir "vcredist.log"
    Check ((Test-Path -LiteralPath $vcLogPath) -and ((Get-Item -LiteralPath $vcLogPath).Length -gt 0)) "Visual C++ runtime log was copied to %LOCALAPPDATA%\Airglow\vcredist.log"

    Write-Host "== Sensor autostart is managed and external OpenRGB startup is preserved =="
    $lhmTask = Get-ScheduledTask -TaskName "LibreHardwareMonitor" -ErrorAction SilentlyContinue
    Check ($null -ne $lhmTask -and $lhmTask.State -eq "Disabled") "task 'LibreHardwareMonitor' is disabled"
    $runBytes = Get-ApprovedBytes $approvedRun "OpenRGB"
    Check ($null -eq $runBytes) "OpenRGB Run entry stays enabled"
    Check ((Get-ItemPropertyValue -Path $runKey -Name "OpenRGB") -eq ('"' + $fakeOrgb + '" --startminimized')) "OpenRGB Run command is unchanged"
    $lnkBytes = Get-ApprovedBytes $approvedStartup "OpenRGB.lnk"
    Check ($null -eq $lnkBytes) "OpenRGB Startup shortcut stays enabled"
    Check ($shell.CreateShortcut((Join-Path $startupDir "OpenRGB.lnk")).TargetPath -eq $fakeOrgb) "OpenRGB Startup shortcut is unchanged"
    $recorded = if ($null -ne $manifest) { @($manifest.disabled_autostarts).Count } else { 0 }
    Check ($recorded -eq 1) "backend.json records only the sensor autostart (got $recorded)"

    Write-Host "== Loopback servers (reported only) =="
    if ($rebootPending) {
        Note "a restart is pending, so the backends may not be running yet"
    }
    try {
        $r = Invoke-WebRequest -Uri "http://127.0.0.1:8085/data.json" -UseBasicParsing -TimeoutSec 5
        Note "LibreHardwareMonitor answered on 127.0.0.1:8085 (HTTP $($r.StatusCode))"
    } catch {
        Note "LibreHardwareMonitor did not answer on 127.0.0.1:8085: $($_.Exception.Message)"
    }
    $sdkAccepted = $false
    $tcp = New-Object Net.Sockets.TcpClient
    try {
        $tcp.Connect("127.0.0.1", 6742)
        $sdkAccepted = $true
        Note "OpenRGB SDK server accepted a connection on 127.0.0.1:6742"
    } catch {
        Note "OpenRGB SDK server did not accept a connection on 127.0.0.1:6742"
    } finally {
        $tcp.Dispose()
    }
    try {
        Confirm-AirglowOpenRgbSession -Backend (Join-Path $backendRoot "Backend") -SdkAccepted $sdkAccepted
    } catch {
        Check $false "could not verify managed OpenRGB permissions and session ($($_.Exception.Message))"
    }

    Write-Host "== App-only upgrade over the managed install =="
    # Repeat the same application-only path used for updates. A reboot can be
    # pending after installing the runtime, so leave all managed tools alone.
    $oldManifestHash = (Get-FileHash -LiteralPath $manifestPath).Hash
    $oldStartup = Get-ItemPropertyValue -LiteralPath $runKey -Name "Airglow"
    $taskXml = @{}
    foreach ($name in @("Airglow Sensors", "Airglow OpenRGB")) {
        if (Get-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue) {
            $taskXml[$name] = Export-ScheduledTask -TaskName $name
        }
    }
    $upgrade = Start-Process -FilePath $Installer -WindowStyle Hidden -ArgumentList @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOBACKEND", "/NOLAUNCH", "/LOG=`"$upgradeLog`""
    ) -PassThru
    if (-not $upgrade.WaitForExit(300000)) { throw "App-only upgrade timed out after 5 minutes. See $upgradeLog" }
    Check ($upgrade.ExitCode -eq 0) "app-only upgrade returned 0 (got $($upgrade.ExitCode))"
    Check ((Get-Content -Raw -LiteralPath $upgradeLog) -match 'Managed hardware setup was skipped by request') "upgrade skipped hardware setup"
    Check ((Get-FileHash -LiteralPath $manifestPath).Hash -eq $oldManifestHash) "backend manifest is unchanged"
    Check ((Get-ItemPropertyValue -LiteralPath $runKey -Name "Airglow") -eq $oldStartup) "sign-in entry is preserved"
    foreach ($name in $taskXml.Keys) {
        Check ((Export-ScheduledTask -TaskName $name) -eq $taskXml[$name]) "task '$name' has not been reconfigured"
    }
    Check (Test-Path -LiteralPath $previewLink) "Preview shortcut survives upgrade"

    Write-Host "== Silent uninstall =="
    $uninstaller = Join-Path $appDir "unins000.exe"
    if (Test-Path -LiteralPath $uninstaller) {
        # Inno Setup starts Phase 2 with /SECONDPHASE before exiting to let it delete
        # unins000.exe. The temporary filename varies by version (_iu*.tmp, _unins.tmp).
        $u = Start-Process -FilePath $uninstaller -ArgumentList @(
            "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/LOG=`"$uninstallLog`""
        ) -PassThru
        $phase2 = $null
        $deadline = (Get-Date).AddMinutes(3)
        while ((Get-Date) -lt $deadline) {
            $cim = Get-CimInstance Win32_Process -Filter "ParentProcessId = $($u.Id)" -ErrorAction SilentlyContinue |
                Where-Object { $_.CommandLine -like '*/SECONDPHASE=*' -and $_.CommandLine.Contains($uninstaller, [StringComparison]::OrdinalIgnoreCase) } |
                Select-Object -First 1
            if ($null -ne $cim) {
                $candidate = Get-Process -Id $cim.ProcessId -ErrorAction SilentlyContinue
                if ($null -ne $candidate) {
                    try {
                        # Retain a handle while the child is alive so we can read its exit code.
                        $null = $candidate.Handle
                        $phase2 = $candidate
                        break
                    } catch {
                        $candidate.Dispose()
                    }
                }
            }
            if ($u.HasExited -and ($u.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $uninstaller))) {
                break
            }
            Start-Sleep -Milliseconds 50
        }
        if (-not $u.WaitForExit([Math]::Max(0, [int]($deadline - (Get-Date)).TotalMilliseconds))) {
            throw "Timed out waiting for uninstaller Phase 1"
        }
        Check ($u.ExitCode -eq 0) "uninstaller Phase 1 exit code is 0 (got $($u.ExitCode))"
        if ($null -ne $phase2) {
            $finished = $phase2.WaitForExit([Math]::Max(0, [int]($deadline - (Get-Date)).TotalMilliseconds))
            Check $finished "uninstaller Phase 2 finished within timeout"
            if ($finished) {
                Check ($phase2.ExitCode -eq 0) "uninstaller Phase 2 exit code is 0 (got $($phase2.ExitCode))"
            }
            $phase2.Dispose()
        } elseif ($u.ExitCode -eq 0) {
            Check (Wait-UninstallSuccess $uninstallLog $deadline) "uninstaller reported success in the log"
        }
    } else {
        Check $false "uninstaller exists"
    }
    Check (-not (Test-Path -LiteralPath (Join-Path $appDir "Airglow.exe"))) "Airglow.exe is removed"
    Check (-not (Test-Path -LiteralPath $startMenu)) "Start Menu folder is removed"
    Check (-not (Test-Path -LiteralPath $backendRoot)) "%ProgramFiles%\Airglow is removed"
    foreach ($task in @("Airglow Sensors", "Airglow OpenRGB")) {
        Check ($null -eq (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue)) "task '$task' is removed"
    }

    Write-Host "== Other copies' autostarts are back on =="
    $lhmTask = Get-ScheduledTask -TaskName "LibreHardwareMonitor" -ErrorAction SilentlyContinue
    Check ($null -ne $lhmTask -and $lhmTask.State -ne "Disabled") "task 'LibreHardwareMonitor' is enabled again"
    Check ($null -eq (Get-ApprovedBytes $approvedRun "OpenRGB")) "Run value 'OpenRGB' StartupApproved override is removed"
    Check ($null -eq (Get-ApprovedBytes $approvedStartup "OpenRGB.lnk")) "Startup shortcut 'OpenRGB.lnk' StartupApproved override is removed"
} finally {
    # Keep the helper's own records next to the installer logs so CI can upload one folder.
    foreach ($name in @("setup.log", "setup-result.json", "vcredist.log")) {
        $src = Join-Path $userDir $name
        if (Test-Path -LiteralPath $src) {
            Copy-Item -LiteralPath $src -Destination (Join-Path $WorkDir "helper-$name") -Force
        }
    }
    foreach ($log in @($installLog, $upgradeLog, (Join-Path $userDir "setup.log"), $uninstallLog)) {
        if (Test-Path -LiteralPath $log) {
            Write-Host ""
            Write-Host "---- $log ----"
            Get-Content -LiteralPath $log | Select-Object -Last 120 | ForEach-Object { Write-Host $_ }
        }
    }
    if ($createdTask) {
        Unregister-ScheduledTask -TaskPath "\" -TaskName "LibreHardwareMonitor" -Confirm:$false -ErrorAction SilentlyContinue
    }
    if ($createdRun) { Remove-ItemProperty -Path $runKey -Name "OpenRGB" -ErrorAction SilentlyContinue }
    if ($createdLink) { Remove-Item -LiteralPath $startupLink -Force -ErrorAction SilentlyContinue }
}

Write-Host ""
if ($failures.Count -gt 0) {
    Write-Host "Smoke test failed: $($failures.Count) check(s)."
    $failures | ForEach-Object { Write-Host "  - $_" }
    exit 1
}
Write-Host "Smoke test passed."
