; Airglow one-click full installer (Inno Setup 6.7+).
;
; The installer itself is per-user and runs without elevation. Optional hardware
; setup requires an administrator account. AirglowSetup.exe requests elevation
; to install PawnIO, unpack the managed tools and register their sign-in tasks.

#ifndef StageDir
  #define StageDir AddBackslash(SourcePath) + "..\dist\installer\stage"
#endif

; build.ps1 verifies both binaries against Cargo.toml. A direct compiler run
; uses the same staged app's text version (including beta) and numeric version.
#ifndef AppVersion
  #define AppVersion GetFileProductVersion(StageDir + "\Airglow.exe")
#endif

#ifndef NumericVersion
  #define NumericVersion GetVersionNumbersString(StageDir + "\Airglow.exe")
#endif

#define AppName "Airglow"
#define AppPublisher "Heavenlystorm"
#define AppURL "https://airglowrgb.com/"
#define AppId "{{7C3F2A64-8F1D-4A7C-9B2E-5D9F3C1A8E42}"

[Setup]
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL=https://github.com/Heavenlystorm/airglow/issues
AppUpdatesURL=https://github.com/Heavenlystorm/airglow/releases/latest
AppCopyright=Copyright (c) 2026 Heavenlystorm. MIT licensed.
VersionInfoCompany={#AppPublisher}
VersionInfoDescription=Airglow RGB, fan curves & telemetry - full installer
VersionInfoOriginalFileName=Airglow-Setup-{#AppVersion}-windows-x64.exe
VersionInfoProductName={#AppName}
VersionInfoVersion={#NumericVersion}
VersionInfoTextVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\Airglow
DefaultGroupName=Airglow
; Skip Welcome, Dir, Program Group, and Tasks so only the single Ready to Install
; confirmation screen appears before installation starts.
DisableWelcomePage=yes
DisableDirPage=yes
DisableProgramGroupPage=yes
AllowNoIcons=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.17763
OutputBaseFilename=Airglow-Setup-{#AppVersion}-windows-x64
SetupIconFile=..\airglow.ico
UninstallDisplayIcon={app}\Airglow.exe
UninstallDisplayName=Airglow
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
WizardStyle=modern
UsePreviousAppDir=yes
RestartApplications=no
CloseApplications=yes
SetupLogging=yes

[Files]
Source: "{#StageDir}\Airglow.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\AirglowSetup.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\airglow.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\FULL_INSTALL.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\docs\*.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "{#StageDir}\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs
#ifndef NoBackend
Source: "{#StageDir}\backend\payload\*"; DestDir: "{app}\backend\payload"; Flags: ignoreversion
#endif

[Icons]
Name: "{userprograms}\Airglow\Airglow"; Filename: "{app}\Airglow.exe"; WorkingDir: "{app}"; IconFilename: "{app}\airglow.ico"; Comment: "RGB lighting, fan control and hardware telemetry"
Name: "{userprograms}\Airglow\Airglow Preview"; Filename: "{app}\Airglow.exe"; Parameters: "--preview"; WorkingDir: "{app}"; IconFilename: "{app}\airglow.ico"; Comment: "Try a sample PC with device output off and separate settings"
Name: "{userprograms}\Airglow\Full install guide"; Filename: "{sys}\notepad.exe"; Parameters: """{app}\FULL_INSTALL.md"""; WorkingDir: "{app}"; Comment: "Read the Airglow full install guide"
Name: "{userprograms}\Airglow\Uninstall Airglow"; Filename: "{uninstallexe}"
Name: "{userdesktop}\Airglow"; Filename: "{app}\Airglow.exe"; WorkingDir: "{app}"; IconFilename: "{app}\airglow.ico"; Check: ShouldCreateDesktopIcon

[Registry]
; Preserve an existing Run value (for example when Airglow is already set to start at
; sign-in or was moved by the updater). On a fresh install, add it and clear any stale
; Task Manager StartupApproved disabled override.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"; ValueType: binary; ValueName: "Airglow"; ValueData: "02 00 00 00 00 00 00 00 00 00 00 00"; Flags: uninsdeletevalue; Check: ShouldResetStartupApproved
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Airglow"; ValueData: """{app}\Airglow.exe"" --background"; Flags: uninsdeletevalue; Check: ShouldInstallAutostart

[Run]
Filename: "{app}\Airglow.exe"; Description: "Launch Airglow"; Flags: nowait postinstall skipifsilent; Check: ShouldOfferLaunch

[UninstallRun]
Filename: "{sys}\reg.exe"; Parameters: "delete ""HKCU\Software\Microsoft\Windows\CurrentVersion\Run"" /v Airglow /f"; Flags: runhidden waituntilterminated; RunOnceId: "RemoveAirglowAutostart"
Filename: "{sys}\reg.exe"; Parameters: "delete ""HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"" /v Airglow /f"; Flags: runhidden waituntilterminated; RunOnceId: "RemoveAirglowAutostartApproved"

[Code]
var
  BackendOutcome: String;
  BackendResume: Boolean;
  BackendExitCode: Integer;
  BackendNotes: String;
  UninstallRebootRequired: Boolean;
  WasAlreadyInstalled: Boolean;
  HadExistingRunValue: Boolean;
  NotesMemo: TNewMemo;
  HardwareChoice, StartupChoice, DesktopChoice: TNewCheckBox;
  ReadyOptionsPlaced: Boolean;

function HasCmdSwitch(const SwitchName: String): Boolean;
var
  I: Integer;
  Arg, Target: String;
begin
  Result := False;
  Target := Uppercase(SwitchName);
  for I := 1 to ParamCount do
  begin
    Arg := Uppercase(ParamStr(I));
    if (Arg = '/' + Target) or (Arg = '-' + Target) or (Arg = '--' + Target) then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

function HardwareOptionAvailable: Boolean;
begin
#ifdef NoBackend
  Result := False;
#else
  Result := not HasCmdSwitch('NOBACKEND');
#endif
end;

function GetTaskUser(Param: String): String;
var
  UserName, UserDomain: String;
begin
  UserName := ExpandConstant('{username}');
  UserDomain := GetEnv('USERDOMAIN');
  if UserDomain <> '' then
    Result := UserDomain + '\' + UserName
  else
    Result := UserName;
end;

// Check the compressed installer's actual contents in Inno's own temporary
// directory. Never execute a payload, open the wizard or accept a destination.
procedure LogEmbeddedHash(const RelativeName: String);
var
  Extracted: String;
begin
  Extracted := ExpandConstant('{tmp}\') + '{app}\' + RelativeName;
  Log('AIRGLOW-SHA256 ' + Lowercase(GetSHA256OfFile(Extracted)) + '  ' + RelativeName);
end;

procedure VerifyEmbeddedBundle;
begin
  try
    if ExtractTemporaryFiles('{app}\Airglow*.exe') <> 2 then
      RaiseException('Expected Airglow and its setup helper.');
    if ExtractTemporaryFiles('{app}\backend\payload\*') <> 5 then
      RaiseException('Expected four hardware payloads and their version lock.');
    LogEmbeddedHash('Airglow.exe');
    LogEmbeddedHash('AirglowSetup.exe');
    LogEmbeddedHash('backend\payload\payload.lock.json');
    LogEmbeddedHash('backend\payload\LibreHardwareMonitor.zip');
    LogEmbeddedHash('backend\payload\OpenRGB.zip');
    LogEmbeddedHash('backend\payload\PawnIO_setup.exe');
    LogEmbeddedHash('backend\payload\vc_redist.x64.exe');
    Log('AIRGLOW-BUNDLE-COMPLETE');
  except
    Log('AIRGLOW-BUNDLE-ERROR ' + GetExceptionMessage);
  end;
end;

// Inno ignores unknown options. A misplaced helper flag must never start a live operation.
function AllowLiveOperation(Silent: Boolean): Boolean;
var
  Msg: String;
begin
  Result := not (HasCmdSwitch('DRY-RUN') or HasCmdSwitch('DRYRUN') or HasCmdSwitch('VERIFYBUNDLE'));
  if not Result then
  begin
    Msg := 'Dry runs are available only in the Airglow helper pack. ' +
      'Follow the package check in FULL_INSTALL.md to verify the unpacked files.';
    Log(Msg);
    if not Silent then
      SuppressibleMsgBox(Msg, mbError, MB_OK, IDOK);
  end;
end;

function InitializeSetup: Boolean;
begin
  if HasCmdSwitch('VERIFYBUNDLE') then
  begin
    Result := False;
    VerifyEmbeddedBundle;
    Exit;
  end;
  Result := AllowLiveOperation(WizardSilent);
end;

function InitializeUninstall: Boolean;
begin
  Result := AllowLiveOperation(UninstallSilent);
end;

function IsFileLocked(const FileName: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := False;
  if not FileExists(FileName) then
    Exit;
  try
    // $0002 = fmOpenReadWrite, $0010 = fmShareExclusive
    Stream := TFileStream.Create(FileName, $0002 or $0010);
    Stream.Free;
  except
    Result := True;
  end;
end;

function WaitForFileUnlocked(const FileName: String; MaxWaitMs: Integer): Boolean;
var
  Waited: Integer;
begin
  Waited := 0;
  while IsFileLocked(FileName) and (Waited < MaxWaitMs) do
  begin
    Sleep(150);
    Waited := Waited + 150;
  end;
  Result := not IsFileLocked(FileName);
end;

function CleanDirArg(const Dir: String): String;
begin
  Result := Dir;
  while (Length(Result) > 0) and (Result[Length(Result)] = '\') do
    Delete(Result, Length(Result), 1);
  if (Length(Result) = 2) and (Result[2] = ':') then
    Result := Result + '\\';
end;

function ShouldSetUpHardware: Boolean;
begin
  // Silent upgrades skip the Ready page but still honor the saved choice.
  Result := HardwareOptionAvailable and HardwareChoice.Checked;
end;

function ShouldCreateDesktopIcon: Boolean;
begin
  Result := HasCmdSwitch('DESKTOPICON');
  if ReadyOptionsPlaced and (not Result) then
    Result := DesktopChoice.Checked;
end;

function ShouldInstallAutostart: Boolean;
var
  Existing: String;
  Expected: String;
begin
  Result := not HasCmdSwitch('NOAUTOSTART');
  if Result and ReadyOptionsPlaced then
    Result := StartupChoice.Checked;
  if not Result then
  begin
    Exit;
  end;
  Expected := '"' + ExpandConstant('{app}\Airglow.exe') + '"';
  if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Airglow', Existing) then
  begin
    // Keep an existing entry for this exact install (and any StartupApproved disabled
    // override the user set). Update a stale entry that points at a moved or portable copy.
    Result := Pos(AnsiLowercase(Expected), AnsiLowercase(Existing)) = 0;
  end
  else
  begin
    // Fresh install: enable autostart by default (toggleable in Settings -> General).
    // Upgrade where the user turned off autostart in Settings: respect their choice.
    Result := not WasAlreadyInstalled;
  end;
end;

function ShouldResetStartupApproved: Boolean;
var
  Approved: AnsiString;
begin
  if not ShouldInstallAutostart then
  begin
    Result := False;
    Exit;
  end;
  // On upgrades or 1.x migrations where Run\Airglow already existed and the user
  // disabled it in Task Manager (StartupApproved odd first byte, e.g. 03 00 ...),
  // update the stale Run path without overwriting their disabled preference.
  if HadExistingRunValue and
     RegQueryBinaryValue(HKCU,
       'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run',
       'Airglow', Approved) and
     (Length(Approved) > 0) and ((Ord(Approved[1]) and 1) = 1) then
  begin
    Log('Preserving existing disabled StartupApproved\Run\Airglow override.');
    Result := False;
    Exit;
  end;
  Result := True;
end;

function IsCleanFinish: Boolean;
begin
  Result := (BackendOutcome = 'ok') and (BackendNotes = '') and ShouldSetUpHardware;
end;

function ShouldOfferLaunch: Boolean;
begin
  Result := (BackendOutcome <> 'reboot') and (not IsCleanFinish) and (not HasCmdSwitch('NOLAUNCH'));
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = wpFinished) and IsCleanFinish;
end;

function NeedRestart: Boolean;
begin
  Result := (BackendOutcome = 'reboot');
end;

function UninstallNeedRestart: Boolean;
begin
  Result := UninstallRebootRequired;
end;

function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if WizardSilent and (BackendExitCode <> 0) and (BackendOutcome <> 'reboot') then
    Result := BackendExitCode;
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo,
  MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
begin
  Result := 'Airglow will install for your account in' + NewLine +
    ExpandConstant('{app}') + NewLine + NewLine;
  if HardwareOptionAvailable then
    Result := Result +
      'Everything is included. Approve Windows administrator access for hardware setup. ' +
      'Airglow keeps your OpenRGB server and startup settings. It may stop other ' +
      'copies of LibreHardwareMonitor and turn off their startup entries.' + NewLine + NewLine +
      'Clear the first option to use your own tools.'
  else
    Result := Result +
      'You can set up sensors, fan control and OpenRGB later in Settings > Sensors and devices.';
end;

function ReadyChoice(const Caption: String; Selected: Boolean): TNewCheckBox;
begin
  Result := TNewCheckBox.Create(WizardForm);
  Result.Parent := WizardForm.ReadyPage;
  Result.Caption := Caption;
  Result.Checked := Selected;
  Result.Visible := False;
end;

procedure PlaceReadyChoice(Choice: TNewCheckBox; var Y: Integer);
begin
  Choice.SetBounds(WizardForm.ReadyMemo.Left, Y, WizardForm.ReadyMemo.Width, ScaleY(20));
  Choice.Anchors := [akLeft, akRight, akBottom];
  Choice.Visible := True;
  Y := Y + ScaleY(23);
end;

procedure PlaceReadyOptions;
var
  ShowStartup, ShowDesktop, ShowHardware: Boolean;
  Reserve, Y: Integer;
begin
  if WizardSilent or ReadyOptionsPlaced then
    Exit;

  // An upgrade must never re-enable a disabled sign-in preference.
  ShowStartup := (not HasCmdSwitch('NOAUTOSTART')) and
    (not FileExists(ExpandConstant('{app}\Airglow.exe'))) and
    (not RegValueExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Airglow'));
  ShowDesktop := (not HasCmdSwitch('DESKTOPICON')) and
    (not FileExists(ExpandConstant('{userdesktop}\Airglow.lnk')));
  ShowHardware := HardwareOptionAvailable;
  Reserve := 0;
  if ShowHardware then Reserve := Reserve + ScaleY(23);
  if ShowStartup then Reserve := Reserve + ScaleY(23);
  if ShowDesktop then Reserve := Reserve + ScaleY(23);
  if Reserve > 0 then
  begin
    WizardForm.ReadyMemo.Height := WizardForm.ReadyMemo.Height - Reserve - ScaleY(8);
    Y := WizardForm.ReadyMemo.Top + WizardForm.ReadyMemo.Height + ScaleY(8);
    if ShowHardware then PlaceReadyChoice(HardwareChoice, Y);
    if ShowStartup then PlaceReadyChoice(StartupChoice, Y);
    if ShowDesktop then PlaceReadyChoice(DesktopChoice, Y);
  end;
  ReadyOptionsPlaced := True;
end;

procedure InitializeWizard;
begin
  WasAlreadyInstalled := False;
  HadExistingRunValue := False;
  ReadyOptionsPlaced := False;
  HardwareChoice := ReadyChoice('Set up &sensors, fan control and OpenRGB',
    GetPreviousData('ManagedHardware', '1') <> '0');
  StartupChoice := ReadyChoice('Start Airglow in the &tray when I sign in', True);
  DesktopChoice := ReadyChoice('Create a &desktop shortcut', False);
  // Notes from the backend helper (for example, which other LibreHardwareMonitor
  // autostarts were turned off) are shown here on the finish page.
  NotesMemo := TNewMemo.Create(WizardForm);
  NotesMemo.Parent := WizardForm.FinishedPage;
  NotesMemo.ReadOnly := True;
  NotesMemo.ScrollBars := ssVertical;
  NotesMemo.WordWrap := True;
  NotesMemo.Visible := False;
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  // /NOBACKEND and payload-free builds skip this run without changing the saved choice.
  if HardwareChoice.Checked then
    SetPreviousData(PreviousDataKey, 'ManagedHardware', '1')
  else
    SetPreviousData(PreviousDataKey, 'ManagedHardware', '0');
end;

function RestartInstructions(Resume: Boolean): String;
begin
  if Resume then
    Result := 'Restart Windows, then open Airglow and choose Finish setup. All required files are already installed.'
  else
    Result := 'Restart Windows, then open Airglow to check your sensors, fans and lighting.';
end;

// Reads the helper's summary file: line 1 status, line 2 message, then one note per line.
function ReadBackendNotes(const FileName: String): String;
var
  Lines: TArrayOfString;
  I, StartAt: Integer;
begin
  Result := '';
  BackendResume := False;
  if not LoadStringsFromFile(FileName, Lines) then
    Exit;
  if (GetArrayLength(Lines) > 0) and (BackendOutcome = 'reboot') then
    BackendResume := Trim(Lines[0]) = 'resume';
  // After a failure the message line says what went wrong, so show it too.
  StartAt := 2;
  if (GetArrayLength(Lines) > 1) and (Pos('failed', Lines[0]) > 0) then
    StartAt := 1;
  for I := StartAt to GetArrayLength(Lines) - 1 do
  begin
    if Trim(Lines[I]) <> '' then
    begin
      if Result <> '' then
        Result := Result + #13#10;
      Result := Result + '- ' + Trim(Lines[I]);
    end;
  end;
end;

// Airglow 1.x was a Squirrel install in %LOCALAPPDATA%\Airglow with its own Installed apps
// entry and start-with-Windows value. Once this install is in place both only point at
// the old copy, so remove them. Its files stay on disk.
procedure RemoveLegacySquirrelEntry;
var
  Key, UninstallString, DisplayVersion, RunValue: String;
begin
  // When autostart is being written, [Registry] replaces this value; otherwise,
  // a 1.x value would keep starting the old app next to this one.
  if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Airglow', RunValue) and
     (Pos(AnsiLowercase(ExpandConstant('{localappdata}\Airglow\')), AnsiLowercase(RunValue)) > 0) then
  begin
    if RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Airglow') then
      Log('Removed the Airglow 1.x start-with-Windows value: ' + RunValue);
  end;

  Key := 'Software\Microsoft\Windows\CurrentVersion\Uninstall\Airglow';
  if not RegQueryStringValue(HKCU, Key, 'UninstallString', UninstallString) then
    Exit;
  if not RegQueryStringValue(HKCU, Key, 'DisplayVersion', DisplayVersion) then
    Exit;
  if (Pos(AnsiLowercase('\Airglow\Update.exe'), AnsiLowercase(UninstallString)) = 0) or
     (Copy(DisplayVersion, 1, 2) <> '1.') then
    Exit;
  if RegDeleteKeyIncludingSubkeys(HKCU, Key) then
    Log('Removed the Airglow ' + DisplayVersion + ' (1.x) Installed apps entry; its files were left in place.')
  else
    Log('Could not remove the Airglow ' + DisplayVersion + ' (1.x) Installed apps entry.');
end;

// --stop-app returns zero both after stopping a matching process and when none is running.
function TryStopApp(const Helper, WorkDir, AppDir: String): Boolean;
var
  ResultCode: Integer;
begin
  Result := False;
  if not FileExists(Helper) then
    Log('Could not check running copies in ' + AppDir + '. AirglowSetup.exe is missing.')
  else if not Exec(Helper, '--stop-app --app-dir "' + CleanDirArg(AppDir) + '"',
    WorkDir, SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    Log('Could not launch AirglowSetup.exe --stop-app: ' + SysErrorMessage(ResultCode))
  else if ResultCode <> 0 then
    Log('Could not stop Airglow in ' + AppDir + ' (exit code ' + IntToStr(ResultCode) + ').')
  else
    Result := True;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  AppDir: String;
  LegacyDir: String;
  LegacyInstall: Boolean;
  Helper: String;
  HelperWorkDir: String;
  TargetExe: String;
begin
  Result := '';
  AppDir := RemoveBackslashUnlessRoot(ExpandConstant('{app}'));
  LegacyDir := RemoveBackslashUnlessRoot(ExpandConstant('{localappdata}\Airglow'));
  LegacyInstall := FileExists(AddBackslash(LegacyDir) + 'Airglow.exe') or
    FileExists(AddBackslash(LegacyDir) + 'Update.exe') or
    FileExists(AddBackslash(LegacyDir) + 'current\Airglow.exe');
  Helper := '';
  HelperWorkDir := ExpandConstant('{tmp}');
  TargetExe := AddBackslash(AppDir) + 'Airglow.exe';
  WasAlreadyInstalled := FileExists(TargetExe);
  HadExistingRunValue := RegValueExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Airglow');

  // An older helper could force the tray app closed before it released its
  // fans. Use only this installer's helper, which asks the app to quit.
  if LegacyInstall or WasAlreadyInstalled then
  begin
    try
      ExtractTemporaryFile('AirglowSetup.exe');
      Helper := ExpandConstant('{tmp}\AirglowSetup.exe');
    except
      Log('Could not extract AirglowSetup.exe. Checking the application lock.');
    end;
  end;

  // The target lock tells us nothing about the old Squirrel process. Do not remove
  // its registration or launch a second copy if we cannot confirm it has stopped.
  if LegacyInstall then
  begin
    if (not TryStopApp(Helper, HelperWorkDir, LegacyDir)) or
       (not WaitForFileUnlocked(AddBackslash(LegacyDir) + 'Airglow.exe', 2500)) or
       (not WaitForFileUnlocked(AddBackslash(LegacyDir) + 'current\Airglow.exe', 2500)) then
    begin
      Result :=
        'Setup could not confirm that the previous Airglow copy has closed.' + #13#10 +
        'Choose Quit Airglow from the system tray, then retry. ' +
        'If this persists, download a fresh copy of the installer.';
      Exit;
    end;
  end;

  if WasAlreadyInstalled and ((not LegacyInstall) or (CompareText(AppDir, LegacyDir) <> 0)) then
    TryStopApp(Helper, HelperWorkDir, AppDir);
  if FileExists(TargetExe) and (not WaitForFileUnlocked(TargetExe, 2500)) then
  begin
    Result :=
      'Airglow is still running (it may be running as Administrator) and its executable could not be replaced.' + #13#10 +
      'Choose Quit Airglow from the system tray, then run the installer again.';
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
  Params: String;
  SummaryFile: String;
begin
  if CurStep = ssPostInstall then
  begin
    BackendOutcome := 'skipped';
    BackendExitCode := 0;
    BackendNotes := '';
    RemoveLegacySquirrelEntry;
#ifndef NoBackend
    if not ShouldSetUpHardware then
    begin
      Log('Managed hardware setup was skipped by request.');
      Exit;
    end;

    if not WizardSilent then
      WizardForm.StatusLabel.Caption :=
        'Setting up hardware. Approve the Windows permission prompt if it appears.'
    else
      WizardForm.StatusLabel.Caption := 'Setting up Airglow backends...';
    WizardForm.Refresh;

    SummaryFile := ExpandConstant('{tmp}\airglow-backend-summary.txt');
    DeleteFile(SummaryFile);
    Params := '--install --payload-dir "' + CleanDirArg(ExpandConstant('{app}\backend\payload')) +
      '" --app-dir "' + CleanDirArg(ExpandConstant('{app}')) + '" --user "' + GetTaskUser('') +
      '" --summary-file "' + SummaryFile + '"';
    try
      if not Exec(ExpandConstant('{app}\AirglowSetup.exe'), Params,
        ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, ResultCode) then
      begin
        Log('Failed to launch AirglowSetup.exe: ' + SysErrorMessage(ResultCode));
        BackendOutcome := 'exec_failed';
        BackendExitCode := 1;
      end
      else
      begin
        Log('AirglowSetup.exe --install exited with code ' + IntToStr(ResultCode));
        if ResultCode = 0 then
        begin
          BackendOutcome := 'ok';
          BackendExitCode := 0;
        end
        else if ResultCode = 3010 then
        begin
          BackendOutcome := 'reboot';
          BackendExitCode := 3010;
        end
        else if ResultCode = 5 then
        begin
          BackendOutcome := 'cancelled';
          BackendExitCode := 5;
        end
        else
        begin
          BackendOutcome := 'failed';
          if ResultCode <> 0 then
            BackendExitCode := ResultCode
          else
            BackendExitCode := 1;
        end;
      end;
    except
      Log('Exception while running AirglowSetup.exe --install.');
      BackendOutcome := 'failed';
      BackendExitCode := 1;
    end;
    BackendNotes := ReadBackendNotes(SummaryFile);
    if BackendNotes <> '' then
      Log('Backend setup notes:' + #13#10 + BackendNotes);
#endif
  end;
  if (CurStep = ssDone) and IsCleanFinish and (not WizardSilent) and (not HasCmdSwitch('NOLAUNCH')) then
  begin
    if not Exec(ExpandConstant('{app}\Airglow.exe'), '', ExpandConstant('{app}'),
      SW_SHOWNORMAL, ewNoWait, ResultCode) then
      Log('Failed to auto-launch Airglow.exe: ' + SysErrorMessage(ResultCode));
  end;
end;

procedure CurPageChanged(CurPageID: Integer);
var
  Top: Integer;
  BottomReserve: Integer;
  AvailableMemoH: Integer;
begin
  if CurPageID = wpReady then
    PlaceReadyOptions;
  if CurPageID = wpFinished then
  begin
    if (BackendOutcome = 'ok') and (BackendNotes = '') then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed. Open it to see which lights, sensors and fans are available.'
    else if BackendOutcome = 'ok' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed. Setup finished with these notes:'
    else if BackendOutcome = 'reboot' then
      WizardForm.FinishedLabel.Caption := RestartInstructions(BackendResume)
    else if BackendOutcome = 'cancelled' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed, but the sensor and fan backend was not set up because administrator permission was declined.' + #13#10 +
        'When you are ready, open Settings > Sensors and devices in Airglow to finish setup.'
    else if BackendOutcome = 'failed' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed, but the sensor and fan backend setup did not finish.' + #13#10 +
        'Check %LOCALAPPDATA%\Airglow\setup.log for details. Retry in Settings > Sensors and devices using a Windows administrator account.'
    else if BackendOutcome = 'exec_failed' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed, but the setup helper could not be started.' + #13#10 +
        'Run the full installer again to restore the helper.'
    else if BackendOutcome = 'skipped' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed. You can connect your own tools or add sensors and fan control later in Settings > Sensors and devices.'
    else
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed.';

    // Re-flow the page: the caption may now be taller, and the notes go below it.
    // Clamp the notes memo height against FinishedPage.ClientHeight so RunList / reboot
    // radio buttons never clip off-screen on HiDPI displays.
    WizardForm.AdjustLabelHeight(WizardForm.FinishedLabel);
    Top := WizardForm.FinishedLabel.Top + WizardForm.FinishedLabel.Height + ScaleY(12);
    if BackendNotes <> '' then
    begin
      BottomReserve := WizardForm.YesRadio.Height + WizardForm.NoRadio.Height + ScaleY(36);
      if WizardForm.RunList.Height + ScaleY(24) > BottomReserve then
        BottomReserve := WizardForm.RunList.Height + ScaleY(24);
      AvailableMemoH := WizardForm.FinishedPage.ClientHeight - Top - BottomReserve;
      if AvailableMemoH > ScaleY(130) then
        AvailableMemoH := ScaleY(130);
      if AvailableMemoH < ScaleY(48) then
        AvailableMemoH := ScaleY(48);
      NotesMemo.Left := WizardForm.FinishedLabel.Left;
      NotesMemo.Width := WizardForm.FinishedLabel.Width;
      NotesMemo.Top := Top;
      NotesMemo.Height := AvailableMemoH;
      NotesMemo.Text := BackendNotes;
      NotesMemo.Visible := True;
      Top := NotesMemo.Top + NotesMemo.Height + ScaleY(12);
    end;
    WizardForm.RunList.Top := Top;
    WizardForm.YesRadio.Top := Top;
    WizardForm.NoRadio.Top := WizardForm.YesRadio.Top + WizardForm.YesRadio.Height + ScaleY(8);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  AppDir: String;
  Helper: String;
  Params: String;
  Msg: String;
  ResultCode: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    UninstallRebootRequired := False;
    AppDir := RemoveBackslashUnlessRoot(ExpandConstant('{app}'));
    Helper := AddBackslash(AppDir) + 'AirglowSetup.exe';

    // Only the installed instance should be asked to quit. Without its helper, rely
    // on the lock check below and avoid killing unrelated portable copies by name.
    TryStopApp(Helper, AppDir, AppDir);
    if FileExists(AddBackslash(AppDir) + 'Airglow.exe') and
       (not WaitForFileUnlocked(AddBackslash(AppDir) + 'Airglow.exe', 2500)) then
    begin
      Log('Airglow.exe is still locked during uninstall.');
      if not UninstallSilent then
      begin
        Msg :=
          'Airglow is still running (it may be running as Administrator) and its files cannot be removed yet.' + #13#10 +
          'Quit Airglow from the system tray (or Task Manager), then run uninstall again.';
        SuppressibleMsgBox(Msg, mbError, MB_OK, IDOK);
      end;
      Abort;
    end;

#ifndef NoBackend
    // Run the backend uninstaller BEFORE Inno removes {app}, AirglowSetup.exe, and
    // unins000.exe. AirglowSetup.exe exits 0 without prompting for UAC when no elevated
    // backend, sign-in tasks, or requested PawnIO driver exist. If UAC is needed and
    // declined or removal fails, allow Retry or Abort cleanly so the uninstaller remains
    // intact instead of stranding elevated tasks.
    if FileExists(Helper) then
    begin
      Params := '--uninstall --user "' + GetTaskUser('') + '"';
      if HasCmdSwitch('REMOVEPAWNIO') or HasCmdSwitch('REMOVE-PAWNIO') then
        Params := Params + ' --remove-pawnio';

      while True do
      begin
        if Exec(Helper, Params, AppDir, SW_HIDE, ewWaitUntilTerminated, ResultCode) then
        begin
          Log('AirglowSetup.exe ' + Params + ' exited with code ' + IntToStr(ResultCode));
          if (ResultCode = 0) or (ResultCode = 3010) then
          begin
            if ResultCode = 3010 then
              UninstallRebootRequired := True;
            Break;
          end;
        end
        else
        begin
          Log('Failed to launch AirglowSetup.exe --uninstall: ' + SysErrorMessage(ResultCode));
          ResultCode := 1;
        end;

        if UninstallSilent then
          Abort;

        if ResultCode = 5 then
          Msg :=
            'Administrator permission is required to remove the Airglow Sensors and Airglow OpenRGB sign-in tasks and %ProgramFiles%\Airglow\Backend.' + #13#10 + #13#10 +
            'Click Retry to approve the Windows permission prompt, or Cancel to abort uninstall (Airglow and its uninstaller will stay intact so you can try again later).'
        else
          Msg :=
            'Airglow could not remove the managed backend (exit code ' + IntToStr(ResultCode) + '). See %LOCALAPPDATA%\Airglow\setup.log for details.' + #13#10 + #13#10 +
            'Click Retry to try again, or Cancel to abort uninstall without removing Airglow''s uninstaller.';

        if SuppressibleMsgBox(Msg, mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then
          Abort;
      end;
    end
    else if DirExists(ExpandConstant('{commonpf}\Airglow\Backend')) then
    begin
      Log('AirglowSetup.exe is missing while %ProgramFiles%\Airglow\Backend still exists.');
      if UninstallSilent then
        Abort;
      Msg :=
        'AirglowSetup.exe is missing from ' + AppDir + '. Removing only the app leaves the managed hardware tools and their sign-in tasks in place.' + #13#10 + #13#10 +
        'Choose Cancel to keep Airglow. Run the full installer again with hardware setup unchecked to restore the helper, then retry uninstall.' + #13#10 + #13#10 +
        'Choose OK to remove only the app.';
      if SuppressibleMsgBox(Msg, mbInformation, MB_OKCANCEL or MB_DEFBUTTON2, IDCANCEL) <> IDOK then
        Abort;
    end;
#endif
  end;
end;
