# Run the production Ready page on a hidden test form without installing
# anything. File, registry and previous-choice checks use simulated state.
[CmdletBinding()]
param([string]$IsccPath = $env:ISCC_PATH)

$ErrorActionPreference = 'Stop'
if (!$IsccPath) {
    $IsccPath = @(
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe')
        (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
}
if (!$IsccPath) { throw 'Supply -IsccPath with the path to the Inno Setup 6.7+ compiler.' }
$compiler = (Resolve-Path -LiteralPath $IsccPath).Path
$root = Join-Path (Split-Path -Parent $PSScriptRoot) ('target\ready-test\' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root -Force | Out-Null
$source = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'Airglow.iss'))

function Get-WizardSection([string]$StartLabel, [string]$EndLabel) {
    $i = $source.IndexOf($StartLabel, [StringComparison]::Ordinal)
    $j = $source.IndexOf($EndLabel, $i + 1, [StringComparison]::Ordinal)
    if ($i -lt 0 -or $j -le $i) { throw "Missing wizard code at $StartLabel" }
    $source.Substring($i, $j - $i)
}

$before = @'
[Setup]
AppName=Airglow form checks
AppVersion=1.0
AppId=AirglowLocalFormTestOnly
DefaultDirName={tmp}\form-check
DisableStartupPrompt=yes
DisableWelcomePage=yes
DisableDirPage=yes
DisableProgramGroupPage=yes
UsePreviousAppDir=no
CreateAppDir=no
Uninstallable=no
CloseApplications=no
PrivilegesRequired=lowest
WizardStyle=modern
OutputBaseFilename=AirglowFormChecks
[Code]
'@
$simulated = @'
var
  SavedHardware: String;

function HasSimulatedRun: Boolean;
begin
  Result := HasCmdSwitch('PREVIOUSAUTOSTART') or HasCmdSwitch('DIRECTRUN') or HasCmdSwitch('SQUIRRELRUN');
end;

function ReadSimulatedRun(var Existing: String): Boolean;
begin
  Result := HasSimulatedRun;
  if HasCmdSwitch('DIRECTRUN') then
    Existing := '"C:\Users\Test\AppData\Local\Airglow\Airglow.exe" --background'
  else if HasCmdSwitch('SQUIRRELRUN') then
    Existing := '"C:\Users\Test\AppData\Local\Airglow\Update.exe" --processStart Airglow.exe'
  else if Result then
    Existing := '"' + ExpandConstant('{app}\Airglow.exe') + '" --background';
end;

function ReadSimulatedApproval(const Key, Name: String; var Approved: AnsiString): Boolean;
begin
  Result := (Key = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run') and
    (Name = 'Airglow');
  if HasCmdSwitch('DISABLEDSTARTUP') then
    Approved := #3#0#0#0
  else
    Approved := #2#0#0#0;
end;

procedure SaveSimulatedChoice(Key: Integer; const Name, Value: String);
begin
  if (Key = 1) and (Name = 'ManagedHardware') then SavedHardware := Value;
end;
'@
$form = (Get-WizardSection 'var' 'function GetTaskUser') + $simulated + [Environment]::NewLine +
    (Get-WizardSection 'function AllowLiveOperation' 'function InitializeSetup') +
    (Get-WizardSection 'function ShouldSetUpHardware' 'function IsCleanFinish') +
    (Get-WizardSection 'procedure RegisterPreviousData' 'procedure RemoveLegacySquirrelEntry') +
    (Get-WizardSection 'function UpdateReadyMemo' 'procedure InitializeWizard')
$form = $form.Replace('if WizardSilent or ReadyOptionsPlaced', "if HasCmdSwitch('TESTSILENT') or ReadyOptionsPlaced")
$form = $form.Replace("RegValueExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Airglow')", 'HasSimulatedRun')
$form = $form.Replace("FileExists(ExpandConstant('{app}\Airglow.exe'))", "HasCmdSwitch('UPGRADE')")
$form = $form.Replace("FileExists(ExpandConstant('{userdesktop}\Airglow.lnk'))", "HasCmdSwitch('PREVIOUSDESKTOP')")
$form = $form.Replace("RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Airglow', Existing)", 'ReadSimulatedRun(Existing)')
$form = $form.Replace('RegQueryBinaryValue(HKCU,', 'ReadSimulatedApproval(')
$form = $form.Replace('procedure RegisterPreviousData(', 'procedure SaveReadyPreference(')
$form = $form.Replace('SetPreviousData(', 'SaveSimulatedChoice(')
$init = Get-WizardSection 'procedure InitializeWizard' '  // Notes from the backend helper'
$init = $init.Replace("GetPreviousData('ManagedHardware', '1') <> '0'", "not HasCmdSwitch('PREVIOUSNOHARDWARE')")
$after = @'
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  WriteStartup, ResetApproval: Boolean;
  SummaryPath, Summary, Notes: String;
begin
  if AllowLiveOperation(True) = HasCmdSwitch('EXPECTBLOCK') then Fail('Incorrect dry-run handling');
  if HasCmdSwitch('RESUME') or HasCmdSwitch('RESTART') then
  begin
    BackendOutcome := 'reboot';
    SummaryPath := ExpandConstant('{tmp}\test-summary.txt');
    if HasCmdSwitch('RESUME') then Summary := 'resume' else Summary := 'reboot';
    SaveStringToFile(SummaryPath, Summary + #13#10 + 'Staged' + #13#10 + 'One note', False);
    Notes := ReadBackendNotes(SummaryPath);
    if (Notes <> '- One note') or (BackendResume <> HasCmdSwitch('RESUME')) then
      Fail('Incorrect handling of restart summary');
    if (Pos('Finish setup', RestartInstructions(BackendResume)) > 0) <> BackendResume then
      Fail('Wrong instructions for hardware handoff');
    BackendOutcome := 'ok';
    Notes := ReadBackendNotes(SummaryPath);
    if BackendResume then Fail('An old summary must not trigger continuation');
  end;
  WizardForm.ReadyMemo.Text := UpdateReadyMemo('  ', #13#10, '', '', '', '', '', '');
  WasAlreadyInstalled := HasCmdSwitch('UPGRADE');
  HadExistingRunValue := HasSimulatedRun;
  PlaceReadyOptions;
  PlaceReadyOptions;
  if HardwareChoice.Visible <> ((not HasCmdSwitch('NOHARDWAREBUILD')) and (not HasCmdSwitch('NOBACKEND')) and (not HasCmdSwitch('TESTSILENT'))) then
    Fail('Incorrect hardware option visibility');
  if StartupChoice.Visible <> ((not WasAlreadyInstalled) and (not HadExistingRunValue) and (not HasCmdSwitch('NOAUTOSTART')) and (not HasCmdSwitch('TESTSILENT'))) then
    Fail('Incorrect Windows startup option visibility');
  if DesktopChoice.Visible <> ((not HasCmdSwitch('PREVIOUSDESKTOP')) and (not HasCmdSwitch('DESKTOPICON')) and (not HasCmdSwitch('TESTSILENT'))) then
    Fail('Incorrect shortcut option visibility');
  if ShouldSetUpHardware = (HasCmdSwitch('NOHARDWAREBUILD') or HasCmdSwitch('NOBACKEND') or HasCmdSwitch('PREVIOUSNOHARDWARE')) then Fail('Wrong default hardware state');
  if ShouldCreateDesktopIcon <> HasCmdSwitch('DESKTOPICON') then Fail('Wrong default desktop icon state');
  // A stale Run path must move to the installed copy even when Task Manager disabled it.
  // A current path, or a user who removed their Run value, needs no registry write.
  WriteStartup := (not HasCmdSwitch('NOAUTOSTART')) and
    (HasCmdSwitch('DIRECTRUN') or HasCmdSwitch('SQUIRRELRUN') or
     ((not WasAlreadyInstalled) and (not HadExistingRunValue)));
  ResetApproval := WriteStartup and not (HadExistingRunValue and HasCmdSwitch('DISABLEDSTARTUP'));
  if ShouldInstallAutostart <> WriteStartup then Fail('Incorrect Run path migration');
  if ShouldResetStartupApproved <> ResetApproval then Fail('Incorrect Task Manager startup override');
  if HasCmdSwitch('PREVIOUSNOHARDWARE') then VerifySavedHardware('0') else VerifySavedHardware('1');
  if HardwareChoice.Visible then begin
    HardwareChoice.Checked := False;
    if ShouldSetUpHardware then Fail('Cannot opt out of hardware setup');
    VerifySavedHardware('0');
    HardwareChoice.Checked := True;
    if not ShouldSetUpHardware then Fail('Cannot opt in to hardware setup');
    VerifySavedHardware('1');
  end;
  if StartupChoice.Visible then begin
    StartupChoice.Checked := False;
    if ShouldInstallAutostart then Fail('Cannot opt out of Windows startup');
    if ShouldResetStartupApproved then Fail('Startup opt-out would reset Task Manager choice');
  end;
  if DesktopChoice.Visible then begin
    DesktopChoice.Checked := True;
    if not ShouldCreateDesktopIcon then Fail('Cannot request a shortcut');
  end;
  if WizardForm.ReadyMemo.Height < ScaleY(80) then Fail('Ready memo too small');
  PreviousBottom := WizardForm.ReadyMemo.Top + WizardForm.ReadyMemo.Height;
  VerifyBounds(HardwareChoice);
  VerifyBounds(StartupChoice);
  VerifyBounds(DesktopChoice);
  RecordResult('PASS memo=' + IntToStr(WizardForm.ReadyMemo.Height) + ' bottom=' +
    IntToStr(PreviousBottom) + ' height=' + IntToStr(WizardForm.ReadyPage.ClientHeight));
  Abort;
end;
'@
$testcode = @'
var
  PreviousBottom: Integer;

procedure RecordResult(const S: String);
begin
  SaveStringToFile(ExpandConstant('{src}\form-state.txt'), S, False);
end;

procedure Fail(const S: String);
begin
  RecordResult('FAIL ' + S);
  Abort;
end;

procedure VerifySavedHardware(const Expected: String);
begin
  SavedHardware := '';
  SaveReadyPreference(1);
  if SavedHardware <> Expected then Fail('Wrong saved hardware choice');
end;

procedure VerifyBounds(Choice: TNewCheckBox);
begin
  if Choice.Visible then begin
    if Choice.Top < PreviousBottom then Fail('Control overlap');
    PreviousBottom := Choice.Top + Choice.Height;
    if PreviousBottom > WizardForm.ReadyPage.ClientHeight then Fail('Control clipped');
  end;
end;
'@
$code = $before + [Environment]::NewLine + $form + $testcode + [Environment]::NewLine + $init + $after
if ($code -match '(?im)^\s*\[(files|icons|registry|run|uninstallrun|installdelete|uninstalldelete)\]|\b(Exec|ShellExec|DeleteFile|FileExists|GetPreviousData|SetPreviousData|RegisterPreviousData)\s*\(|\bReg(Write|Query|ValueExists|Delete)') {
    throw 'Expected only a simulated test form. Check the Ready page source and test substitutions.'
}
$iss = Join-Path $root 'check.iss'
[IO.File]::WriteAllText($iss, $code, [Text.UTF8Encoding]::new($true))
$exe = Join-Path $root 'AirglowFormChecks.exe'
$state = Join-Path $root 'form-state.txt'
$cases = @(
    '/FRESH', '/UPGRADE', '/PREVIOUSAUTOSTART', '/PREVIOUSDESKTOP',
    '/RESUME /UPGRADE', '/RESTART',
    '/NOBACKEND', '/NOAUTOSTART', '/DESKTOPICON',
    '/NOBACKEND /NOAUTOSTART /DESKTOPICON', '/TESTSILENT',
    '/TESTSILENT /NOBACKEND /NOAUTOSTART /DESKTOPICON',
    '/UPGRADE /PREVIOUSNOHARDWARE', '/TESTSILENT /UPGRADE /PREVIOUSNOHARDWARE',
    '/UPGRADE /PREVIOUSNOHARDWARE /NOBACKEND',
    '/UPGRADE /PREVIOUSAUTOSTART /PREVIOUSDESKTOP',
    '/UPGRADE /PREVIOUSAUTOSTART /DISABLEDSTARTUP /PREVIOUSNOHARDWARE',
    '/UPGRADE /DIRECTRUN /PREVIOUSDESKTOP',
    '/UPGRADE /DIRECTRUN /DISABLEDSTARTUP /PREVIOUSNOHARDWARE',
    '/TESTSILENT /UPGRADE /DIRECTRUN /DISABLEDSTARTUP /PREVIOUSDESKTOP /NOBACKEND /DESKTOPICON',
    '/TESTSILENT /UPGRADE /DIRECTRUN /NOBACKEND /NOAUTOSTART',
    '/SQUIRRELRUN /DISABLEDSTARTUP', '/SQUIRRELRUN', '/FRESH /DISABLEDSTARTUP',
    '/EXPECTBLOCK --dry-run', '/EXPECTBLOCK /DRYRUN', '/EXPECTBLOCK /DRY-RUN', '/EXPECTBLOCK /VERIFYBUNDLE'
)
foreach ($noBackend in @($false, $true)) {
    $defines = @()
    $flagsToTest = $cases
    if ($noBackend) {
        $defines = @('/DNoBackend=1')
        $flagsToTest = @(
            '/NOHARDWAREBUILD', '/NOHARDWAREBUILD /UPGRADE', '/NOHARDWAREBUILD /TESTSILENT',
            '/NOHARDWAREBUILD /UPGRADE /DIRECTRUN /DISABLEDSTARTUP /PREVIOUSNOHARDWARE'
        )
    }
    & $compiler /Q "/O$root" @defines $iss
    if ($LASTEXITCODE) { throw "Compiler failed with exit code $LASTEXITCODE" }
    foreach ($flags in $flagsToTest) {
        Set-Content -LiteralPath $state -Value 'INCOMPLETE'
        $arguments = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=check.log $flags"
        $proc = Start-Process -FilePath $exe -ArgumentList $arguments -WorkingDirectory $root -WindowStyle Hidden -PassThru
        if (!$proc.WaitForExit(30000)) { throw "Test form timed out with $flags" }
        # The form always aborts before installation. Its status file is the assertion result.
        $line = Get-Content -LiteralPath $state -Raw
        Write-Output "$flags $line"
        if (!$line.StartsWith('PASS')) { throw "Wizard test failed for $flags with exit $($proc.ExitCode)" }
    }
}
