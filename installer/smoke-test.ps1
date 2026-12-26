# Installs the built Airglow installer silently, checks what it set up, uninstalls it and
# checks that everything was removed or restored. Runs on a disposable GitHub Actions
# Windows runner (administrator, UAC off). Do not run it on a PC you use: it installs
# PawnIO and the managed backend and adds fake LibreHardwareMonitor/OpenRGB autostarts.
#
# Hosted runners have no interactive desktop, so sign-in tasks cannot show tray apps
# there. Port checks are reported but do not fail the run; a real-PC test covers them.

param(
    [Parameter(Mandatory = $true)][string]$Installer,
    [string]$WorkDir = (Join-Path ([IO.Path]::GetTempPath()) "airglow-smoke")
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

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
New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null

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
$fakeDir = Join-Path $WorkDir "other-copies"
$installLog = Join-Path $WorkDir "install.log"
$upgradeLog = Join-Path $WorkDir "upgrade.log"
$uninstallLog = Join-Path $WorkDir "uninstall.log"

try {
    Write-Host "== Fake autostarts for other copies of LibreHardwareMonitor and OpenRGB =="
    New-Item -ItemType Directory -Force -Path $fakeDir | Out-Null
    $fakeLhm = Join-Path $fakeDir "LibreHardwareMonitor.exe"
    $fakeOrgb = Join-Path $fakeDir "OpenRGB.exe"
    Copy-Item -LiteralPath (Join-Path $env:SystemRoot "System32\whoami.exe") -Destination $fakeLhm
    Copy-Item -LiteralPath (Join-Path $env:SystemRoot "System32\whoami.exe") -Destination $fakeOrgb
    $action = New-ScheduledTaskAction -Execute $fakeLhm
    $trigger = New-ScheduledTaskTrigger -AtLogOn
    Register-ScheduledTask -TaskName "LibreHardwareMonitor" -Action $action -Trigger $trigger -Force | Out-Null
    # A fresh runner profile may have neither the Run key nor a Startup folder yet.
    if (-not (Test-Path -LiteralPath $runKey)) { New-Item -Path $runKey -Force | Out-Null }
    New-Item -ItemType Directory -Force -Path $startupDir | Out-Null
    New-ItemProperty -Path $runKey -Name "OpenRGB" -Value "`"$fakeOrgb`" --startminimized" -PropertyType String -Force | Out-Null
    $shell = New-Object -ComObject WScript.Shell
    $lnk = $shell.CreateShortcut((Join-Path $startupDir "OpenRGB.lnk"))
    $lnk.TargetPath = $fakeOrgb
    $lnk.Save()
    Remove-ItemProperty -Path $approvedRun -Name "OpenRGB" -ErrorAction SilentlyContinue
    Remove-ItemProperty -Path $approvedStartup -Name "OpenRGB.lnk" -ErrorAction SilentlyContinue

    Write-Host "== Silent install =="
    # The runner already has the Visual C++ runtime; make the helper run the bundled
    # redistributable anyway so its exit-code handling is exercised.
    $env:AIRGLOW_SETUP_FORCE_VCREDIST = "1"
    $p = Start-Process -FilePath $Installer -ArgumentList @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/RESTARTEXITCODE=3010", "/LOG=`"$installLog`""
    ) -Wait -PassThru
    Remove-Item Env:\AIRGLOW_SETUP_FORCE_VCREDIST
    Check ($p.ExitCode -eq 0 -or $p.ExitCode -eq 3010) "installer exit code is 0 or 3010 (got $($p.ExitCode))"
    $rebootPending = $p.ExitCode -eq 3010

    Write-Host "== What the install set up =="
    foreach ($file in @("Airglow.exe", "AirglowSetup.exe", "unins000.exe", "backend\payload\vc_redist.x64.exe")) {
        Check (Test-Path -LiteralPath (Join-Path $appDir $file)) "$file is installed"
    }
    Check (Test-Path -LiteralPath $startMenu) "Start Menu folder exists"
    $previewLink = Join-Path $startMenu "Airglow Preview.lnk"
    Check (Test-Path -LiteralPath $previewLink) "Preview shortcut exists"
    if (Test-Path -LiteralPath $previewLink) {
        $preview = $shell.CreateShortcut($previewLink)
        Check ($preview.TargetPath -eq (Join-Path $appDir "Airglow.exe") -and $preview.Arguments -eq "--preview") "Preview shortcut launches the isolated profile"
    }
    Check ($null -ne (Get-ScheduledTask -TaskName "Airglow Sensors" -ErrorAction SilentlyContinue)) "task 'Airglow Sensors' is registered"
    Check (Test-Path -LiteralPath $manifestPath) "backend.json exists"
    $manifest = if (Test-Path -LiteralPath $manifestPath) { Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json } else { $null }
    $resultPath = Join-Path $userDir "setup-result.json"
    $result = if (Test-Path -LiteralPath $resultPath) { Get-Content -Raw -LiteralPath $resultPath | ConvertFrom-Json } else { $null }
    Check ($null -ne $result -and $result.ok) "setup-result.json reports success"
    if ($null -ne $result) {
        Write-Host "  setup message: $($result.message)"
        foreach ($w in $result.warnings) { Write-Host "  setup note: $w" }
    }

    $setupLog = Join-Path $userDir "setup.log"
    $logText = if (Test-Path -LiteralPath $setupLog) { Get-Content -Raw -LiteralPath $setupLog } else { "" }
    $vcMatch = [regex]::Match($logText, "Visual C\+\+ runtime setup exited with code (-?\d+)")
    Check $vcMatch.Success "bundled Visual C++ runtime installer ran"
    $vcCode = $null
    if ($vcMatch.Success) {
        $vcCode = [int]$vcMatch.Groups[1].Value
        Check ($vcCode -in @(0, 1638, 350, 3010, 1641)) "Visual C++ runtime installer reported expected code (code $vcCode)"
    }
    if ($vcCode -ne 350) {
        Check ($null -ne (Get-ScheduledTask -TaskName "Airglow OpenRGB" -ErrorAction SilentlyContinue)) "task 'Airglow OpenRGB' is registered"
        Check ($logText -match "Visual C\+\+ runtime [0-9.]+ is present") "Visual C++ runtime check passes after setup"
    } else {
        Note "Visual C++ runtime installer returned 350 (ERROR_FAIL_NOACTION_REBOOT on runner); skipping OpenRGB task presence check"
    }
    $vcLogPath = Join-Path $userDir "vcredist.log"
    Check ((Test-Path -LiteralPath $vcLogPath) -and ((Get-Item -LiteralPath $vcLogPath).Length -gt 0)) "Visual C++ runtime log was copied to %LOCALAPPDATA%\Airglow\vcredist.log"

    Write-Host "== Other copies' autostarts are turned off =="
    $lhmTask = Get-ScheduledTask -TaskName "LibreHardwareMonitor" -ErrorAction SilentlyContinue
    Check ($null -ne $lhmTask -and $lhmTask.State -eq "Disabled") "task 'LibreHardwareMonitor' is disabled"
    $runBytes = Get-ApprovedBytes $approvedRun "OpenRGB"
    Check ($null -ne $runBytes -and ($runBytes[0] -band 1) -eq 1) "Run value 'OpenRGB' is turned off in StartupApproved"
    $lnkBytes = Get-ApprovedBytes $approvedStartup "OpenRGB.lnk"
    Check ($null -ne $lnkBytes -and ($lnkBytes[0] -band 1) -eq 1) "Startup shortcut 'OpenRGB.lnk' is turned off in StartupApproved"
    $recorded = if ($null -ne $manifest) { @($manifest.disabled_autostarts).Count } else { 0 }
    Check ($recorded -eq 3) "backend.json records 3 turned-off entries (got $recorded)"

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
    $tcp = New-Object Net.Sockets.TcpClient
    try {
        $tcp.Connect("127.0.0.1", 6742)
        Note "OpenRGB SDK server accepted a connection on 127.0.0.1:6742"
    } catch {
        Note "OpenRGB SDK server did not accept a connection on 127.0.0.1:6742"
    } finally {
        $tcp.Dispose()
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
    ) -Wait -PassThru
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
    Unregister-ScheduledTask -TaskName "LibreHardwareMonitor" -Confirm:$false -ErrorAction SilentlyContinue
    Remove-ItemProperty -Path $runKey -Name "OpenRGB" -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath (Join-Path $startupDir "OpenRGB.lnk") -Force -ErrorAction SilentlyContinue
}

Write-Host ""
if ($failures.Count -gt 0) {
    Write-Host "Smoke test failed: $($failures.Count) check(s)."
    $failures | ForEach-Object { Write-Host "  - $_" }
    exit 1
}
Write-Host "Smoke test passed."
