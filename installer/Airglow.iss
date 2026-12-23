; Airglow one-click full installer (Inno Setup 6.7+).
;
; The installer itself is per-user and runs without elevation. After copying the app,
; it launches AirglowSetup.exe, which asks for administrator permission once to install
; PawnIO, unpack the managed LibreHardwareMonitor/OpenRGB backends to Program Files,
; and register their sign-in tasks.

#ifndef AppVersion
  #define AppVersion "3.2.0"
#endif

#ifndef NumericVersion
  #define NumericVersion "3.2.0.0"
#endif

#ifndef StageDir
  #define StageDir "..\dist\installer\stage"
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
AppUpdatesURL=https://github.com/Heavenlystorm/airglow/releases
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
Source: "{#StageDir}\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs
#ifndef NoBackend
Source: "{#StageDir}\backend\payload\*"; DestDir: "{app}\backend\payload"; Flags: ignoreversion
#endif

[Icons]
Name: "{userprograms}\Airglow\Airglow"; Filename: "{app}\Airglow.exe"; WorkingDir: "{app}"; IconFilename: "{app}\airglow.ico"; Comment: "RGB lighting, fan control and hardware telemetry"
Name: "{userprograms}\Airglow\Full install guide"; Filename: "{sys}\notepad.exe"; Parameters: """{app}\FULL_INSTALL.md"""; WorkingDir: "{app}"; Comment: "Read the Airglow full install guide"
Name: "{userprograms}\Airglow\Uninstall Airglow"; Filename: "{uninstallexe}"
Name: "{userdesktop}\Airglow"; Filename: "{app}\Airglow.exe"; WorkingDir: "{app}"; IconFilename: "{app}\airglow.ico"; Check: HasCmdSwitch('DESKTOPICON')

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
  BackendExitCode: Integer;
  BackendNotes: String;
  UninstallRebootRequired: Boolean;
  WasAlreadyInstalled: Boolean;
  HadExistingRunValue: Boolean;
  NotesMemo: TNewMemo;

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

function ShouldInstallAutostart: Boolean;
var
  Existing: String;
  Expected: String;
begin
  if HasCmdSwitch('NOAUTOSTART') then
  begin
    Result := False;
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
  Result := (BackendOutcome = 'ok') and (BackendNotes = '') and (not HasCmdSwitch('NOBACKEND'));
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

procedure InitializeWizard;
begin
  WasAlreadyInstalled := False;
  HadExistingRunValue := False;
  // Notes from the backend helper (for example, which other LibreHardwareMonitor/OpenRGB
  // autostarts were turned off) are shown here on the finish page.
  NotesMemo := TNewMemo.Create(WizardForm);
  NotesMemo.Parent := WizardForm.FinishedPage;
  NotesMemo.ReadOnly := True;
  NotesMemo.ScrollBars := ssVertical;
  NotesMemo.WordWrap := True;
  NotesMemo.Visible := False;
end;

// Reads the helper's summary file: line 1 status, line 2 message, then one note per line.
function ReadBackendNotes(const FileName: String): String;
var
  Lines: TArrayOfString;
  I, StartAt: Integer;
begin
  Result := '';
  if not LoadStringsFromFile(FileName, Lines) then
    Exit;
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

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
  AppDir: String;
  LegacyDir: String;
  Helper: String;
  HelperWorkDir: String;
  TargetExe: String;
begin
  Result := '';
  AppDir := RemoveBackslashUnlessRoot(ExpandConstant('{app}'));
  LegacyDir := RemoveBackslashUnlessRoot(ExpandConstant('{localappdata}\Airglow'));
  Helper := AddBackslash(AppDir) + 'AirglowSetup.exe';
  HelperWorkDir := AppDir;
  TargetExe := AddBackslash(AppDir) + 'Airglow.exe';
  WasAlreadyInstalled := FileExists(TargetExe);
  HadExistingRunValue := RegValueExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Airglow');

  // Stop any running tray copy gracefully before replacing the executable so Airglow can
  // release LHM Super I/O fan channels and park NZXT USB fans. When {app}\AirglowSetup.exe
  // is not on disk yet (fresh install or 1.x migration), extract the bundled helper to {tmp}.
  if not FileExists(Helper) then
  begin
    try
      ExtractTemporaryFile('AirglowSetup.exe');
      Helper := ExpandConstant('{tmp}\AirglowSetup.exe');
      HelperWorkDir := ExpandConstant('{tmp}');
    except
      Log('Could not extract temporary AirglowSetup.exe; falling back to taskkill.exe.');
      Helper := '';
    end;
  end;

  if (Helper <> '') and FileExists(Helper) then
  begin
    Exec(Helper, '--stop-app --app-dir "' + CleanDirArg(AppDir) + '"',
      HelperWorkDir, SW_HIDE, ewWaitUntilTerminated, ResultCode);
    if (CompareText(CleanDirArg(AppDir), CleanDirArg(LegacyDir)) <> 0) and
       (FileExists(AddBackslash(LegacyDir) + 'Airglow.exe') or
        FileExists(AddBackslash(LegacyDir) + 'Update.exe') or
        FileExists(AddBackslash(LegacyDir) + 'current\Airglow.exe')) then
      Exec(Helper, '--stop-app --app-dir "' + CleanDirArg(LegacyDir) + '"',
        HelperWorkDir, SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end
  else
  begin
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM Airglow.exe /F', '',
      SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Sleep(350);
  end;

  if FileExists(TargetExe) and (not WaitForFileUnlocked(TargetExe, 2500)) then
  begin
    Result :=
      'Airglow is still running (it may be running as Administrator) and its executable could not be replaced.' + #13#10 +
      'Quit Airglow from the system tray (or Task Manager), then run the installer again.';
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
    if HasCmdSwitch('NOBACKEND') then
    begin
      Log('Skipping managed backend setup because /NOBACKEND was specified.');
      Exit;
    end;

    if not WizardSilent then
      WizardForm.StatusLabel.Caption :=
        'Setting up sensors, fan control and OpenRGB... approve the Windows permission prompt.'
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
  if CurPageID = wpFinished then
  begin
    if (BackendOutcome = 'ok') and (BackendNotes = '') then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed. Sensors, fan control and OpenRGB are installed and running.'
    else if BackendOutcome = 'ok' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed. Setup finished with these notes:'
    else if BackendOutcome = 'reboot' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed. Restart Windows to finish setting up sensors, fan control and lighting.'
    else if BackendOutcome = 'cancelled' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed, but the sensor and fan backend was not set up because administrator permission was declined.' + #13#10 +
        'Open Settings > Sensors and devices in Airglow and click Install everything (or Repair full install if shown) when you are ready.'
    else if BackendOutcome = 'failed' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed, but the sensor and fan backend setup did not finish.' + #13#10 +
        'Open Settings > Sensors and devices in Airglow and click Install everything or Repair full install. See %LOCALAPPDATA%\Airglow\setup.log for details.'
    else if BackendOutcome = 'exec_failed' then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed, but the setup helper could not be started.' + #13#10 +
        'Open Settings > Sensors and devices in Airglow and click Install everything.'
    else if HasCmdSwitch('NOBACKEND') then
      WizardForm.FinishedLabel.Caption :=
        'Airglow is installed. Backend setup was skipped (/NOBACKEND).'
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

    // Stop the installed Airglow instance first (scoped to {app} when the helper is present)
    // so separate portable/dev copies are not killed unnecessarily.
    if FileExists(Helper) then
    begin
      Exec(Helper, '--stop-app --app-dir "' + CleanDirArg(AppDir) + '"',
        AppDir, SW_HIDE, ewWaitUntilTerminated, ResultCode);
    end
    else
    begin
      Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM Airglow.exe /F', '',
        SW_HIDE, ewWaitUntilTerminated, ResultCode);
      Sleep(350);
    end;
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
      if not UninstallSilent then
      begin
        Msg :=
          'AirglowSetup.exe is missing from ' + AppDir + ', so Airglow cannot automatically remove its managed sensor/OpenRGB backend in %ProgramFiles%\Airglow\Backend.' + #13#10 + #13#10 +
          'Click OK to continue removing the Airglow app (you can delete the "Airglow Sensors" and "Airglow OpenRGB" tasks in Task Scheduler and %ProgramFiles%\Airglow\Backend manually), or Cancel to abort.';
        if SuppressibleMsgBox(Msg, mbInformation, MB_OKCANCEL, IDCANCEL) <> IDOK then
          Abort;
      end;
    end;
#endif
  end;
end;
