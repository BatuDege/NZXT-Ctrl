#ifndef AppVersion
  #error AppVersion must be supplied by build-setup.ps1
#endif

#define AppName "NZXT Ctrl"
#define AppExe "NZXT-Ctrl.exe"
#define RunKey "Software\Microsoft\Windows\CurrentVersion\Run"
#define ServicesKey "SYSTEM\CurrentControlSet\Services\"
#define PawnIOUninstallKey "SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO"

[Setup]
AppId={{32B6C129-8493-4E4C-A322-8C557D757837}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=NZXT Ctrl
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\NZXT-Ctrl
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\{#AppExe}
OutputDir=..\target\installer
OutputBaseFilename=NZXT-Ctrl-Setup
SetupIconFile=..\assets\app-icon.ico
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
UsePreviousTasks=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "german"; MessagesFile: "compiler:Languages\German.isl"

[CustomMessages]
english.SensorTask=Install PawnIO and the NZXT Ctrl Sensor Service
german.SensorTask=PawnIO und den NZXT Ctrl Sensordienst installieren
english.SensorInstallFailed=Sensor setup did not complete. You can try again from System Info in NZXT Ctrl.
german.SensorInstallFailed=Das Sensor-Setup wurde nicht abgeschlossen. Du kannst es in NZXT Ctrl unter Systeminfo erneut starten.
english.RemoveSensorService=Remove the NZXT Ctrl Sensor Service as well?
german.RemoveSensorService=Soll auch der NZXT Ctrl Sensordienst entfernt werden?
english.RemovePawnIO=Remove PawnIO as well? Other programs on this computer may use it.
german.RemovePawnIO=Soll auch PawnIO entfernt werden? Andere Programme auf diesem Computer können den Treiber verwenden.
english.SensorRemovalFailed=The sensor service could not be removed. You can retry by running setup again.
german.SensorRemovalFailed=Der Sensordienst konnte nicht entfernt werden. Du kannst das Setup erneut ausführen und die Deinstallation wiederholen.
english.PawnIORemovalFailed=PawnIO removal did not complete. You can try again in Windows Settings under Installed apps.
german.PawnIORemovalFailed=Die PawnIO-Deinstallation wurde nicht abgeschlossen. Du kannst sie in den Windows-Einstellungen unter Installierte Apps erneut starten.
english.CloseAppFailed=NZXT Ctrl could not be closed. Close the app and its fan agent in the notification area, then run the uninstaller again.
german.CloseAppFailed=NZXT Ctrl konnte nicht beendet werden. Schließe die App und ihren Lüfter-Agenten im Infobereich und starte die Deinstallation erneut.
english.RemoveProfiles=Permanently delete your saved NZXT Ctrl profiles and their settings from %1?
german.RemoveProfiles=Gespeicherte NZXT-Ctrl-Profile und die darin enthaltenen Einstellungen dauerhaft aus %1 löschen?
english.ProfileRemovalFailed=The profile files in %1 could not be completely deleted.
german.ProfileRemovalFailed=Die Profildateien in %1 konnten nicht vollständig gelöscht werden.

[Tasks]
Name: "sensors"; Description: "{cm:SensorTask}"; Flags: unchecked

[Files]
Source: "..\target\x86_64-pc-windows-msvc\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY-NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\pawnio\NOTICE.md"; DestDir: "{app}\licenses\pawnio"; Flags: ignoreversion
Source: "..\assets\pawnio\COPYING"; DestDir: "{app}\licenses\pawnio"; Flags: ignoreversion
Source: "close-installed-app.ps1"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent unchecked

[Code]
function GetFileAttributes(const FileName: String): Cardinal;
  external 'GetFileAttributesW@kernel32.dll stdcall';

procedure CloseInstalledApp;
var
  AppExe: String;
  Arguments: String;
  ResultCode: Integer;
begin
  AppExe := ExpandConstant('{app}\{#AppExe}');
  if not FileExists(AppExe) then
    Exit;
  Arguments := '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' +
    ExpandConstant('{app}\close-installed-app.ps1') + '" -AppExe "' + AppExe + '"';
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    Arguments, '', SW_HIDE, ewWaitUntilTerminated, ResultCode) or (ResultCode <> 0) then
  begin
    SuppressibleMsgBox(CustomMessage('CloseAppFailed'), mbError, MB_OK, IDOK);
    Abort;
  end;
end;

procedure RemoveProfiles;
var
  ProfileDir: String;
  ProfileFile: String;
  Deleted: Boolean;
begin
  ProfileDir := ExpandConstant('{localappdata}\NZXT-Ctrl');
  if not DirExists(ProfileDir) then
    Exit;
  if MsgBox(FmtMessage(CustomMessage('RemoveProfiles'), [ProfileDir]), mbConfirmation,
    MB_YESNO or MB_DEFBUTTON2) <> IDYES then
    Exit;

  Deleted := False;
  { Do not follow a junction or directory symlink. }
  if (GetFileAttributes(ProfileDir) and $400) = 0 then
  begin
    ProfileFile := ProfileDir + '\profiles.json';
    Deleted := not FileExists(ProfileFile) or DeleteFile(ProfileFile);
    Deleted := DelTree(ProfileDir + '\profiles.*.tmp', False, True, False) and Deleted;
    RemoveDir(ProfileDir);
  end;
  if not Deleted then
    MsgBox(FmtMessage(CustomMessage('ProfileRemovalFailed'), [ProfileDir]), mbError, MB_OK);
end;

function RunSensorSetup(const Arguments: String): Boolean;
var
  ResultCode: Integer;
begin
  Result := Exec(ExpandConstant('{app}\{#AppExe}'), Arguments, '', SW_HIDE,
    ewWaitUntilTerminated, ResultCode) and (ResultCode = 0);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and not WizardSilent and WizardIsTaskSelected('sensors') then
    if not RunSensorSetup('--setup-install-sensors') then
      MsgBox(CustomMessage('SensorInstallFailed'), mbError, MB_OK);
end;

procedure RemoveSensorComponents;
var
  PawnIOUninstaller: String;
  ResultCode: Integer;
begin
  if RegKeyExists(HKLM, '{#ServicesKey}NZXTCtrlSensors') then
  begin
    if MsgBox(CustomMessage('RemoveSensorService'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) <> IDYES then
      Exit;
    if not RunSensorSetup('--setup-uninstall-sensor-service') then
    begin
      MsgBox(CustomMessage('SensorRemovalFailed'), mbError, MB_OK);
      Exit;
    end;
  end;
  if RegKeyExists(HKLM64, '{#PawnIOUninstallKey}') then
    if MsgBox(CustomMessage('RemovePawnIO'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
    begin
      PawnIOUninstaller := ExpandConstant('{commonpf64}\PawnIO\uninstall.exe');
      if not ShellExec('runas', PawnIOUninstaller, '-uninstall', '', SW_SHOWNORMAL,
        ewWaitUntilTerminated, ResultCode) or ((ResultCode <> 0) and (ResultCode <> 3010)) then
        MsgBox(CustomMessage('PawnIORemovalFailed'), mbError, MB_OK);
    end;
end;

procedure RemoveAppStartupEntry(const ValueName: String);
var
  Command: String;
  Prefix: String;
begin
  Prefix := '"' + ExpandConstant('{app}\{#AppExe}') + '" ';
  if RegQueryStringValue(HKCU, '{#RunKey}', ValueName, Command) then
    if CompareText(Copy(Command, 1, Length(Prefix)), Prefix) = 0 then
      RegDeleteValue(HKCU, '{#RunKey}', ValueName);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    CloseInstalledApp;
    if not UninstallSilent then
      RemoveSensorComponents;
    { The optional component prompts can be open long enough to restart the app. }
    CloseInstalledApp;
  end;
  if CurUninstallStep = usPostUninstall then
  begin
    RemoveAppStartupEntry('NZXT Ctrl Battery Agent');
    RemoveAppStartupEntry('NZXT Ctrl Fan Agent');
    RemoveAppStartupEntry('NZXT Ctrl Lighting');
    if not UninstallSilent then
      RemoveProfiles;
  end;
end;
