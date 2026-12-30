; Per-user installer: no administrator prompt, no service, nothing outside the
; user's own folders. Built with Inno Setup 6:
;   ISCC /DAppVersion=0.1.0 /DSource=<folder with both programs> /O<output> mesh.iss
#ifndef AppVersion
  #error Pass /DAppVersion=1.2.3
#endif
#ifndef Source
  #error Pass /DSource=<folder with mesh-tray.exe and mesh-panel.exe>
#endif

[Setup]
; Names this app to Windows across versions. Never change it.
AppId={{6B1F0C4E-52F3-4E0B-9C1D-7C3A5D0E8F21}
AppName=Mesh
AppVersion={#AppVersion}
AppPublisher=Mesh-LLM
AppPublisherURL=https://github.com/Mesh-LLM/mesh-app
DefaultDirName={localappdata}\Programs\Mesh
PrivilegesRequired=lowest
DisableDirPage=yes
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\..\assets\Mesh.ico
UninstallDisplayIcon={app}\mesh-tray.exe
OutputBaseFilename=Mesh-{#AppVersion}-windows-x64-UNSIGNED-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Files]
Source: "{#Source}\mesh-tray.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\mesh-panel.exe"; DestDir: "{app}"; Flags: ignoreversion
; Visual C++, for a PC that never got it.
Source: "{#Source}\*.dll"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Mesh"; Filename: "{app}\mesh-tray.exe"

[Registry]
; The app writes this when "Start Mesh when you sign in" is on. Removing the
; app must not leave Windows starting a file that is gone.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Mesh"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\mesh-tray.exe"; Description: "Open Mesh"; Flags: nowait postinstall skipifsilent

; Removing the app keeps ~\.mesh-app and ~\.mesh-llm: they hold the user's
; settings, identity and wallet, which cannot be made again. The models stay
; too, in a folder that other programs use.

[Code]
const
  StillOpen = 'Mesh is still open. Quit it from its icon near the clock, then try again.';
  OtherOpen = 'Mesh is installed, but another copy of it is still open. Quit that one from its icon near the clock, then open Mesh.';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

// Windows neither replaces nor removes programs that run: make an open Mesh
// quit first. This waits until its engine has stopped too. 1 is what Mesh
// answers when it is still open. A program that does not even start, damaged or
// refused by an antivirus, is not open: the update may well repair it.
function MeshIsClosed(): Boolean;
var
  App: String;
  ResultCode: Integer;
begin
  Result := True;
  App := ExpandConstant('{app}\mesh-tray.exe');
  if FileExists(App) then
    if Exec(App, '--quit', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
      Result := ResultCode <> 1;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not MeshIsClosed() then
    Result := StillOpen;
end;

// Someone who tried the zip first may still have that copy open, and starting
// with Windows. Only one Mesh runs at a time: "Open Mesh" would show the old one.
procedure CurStepChanged(CurStep: TSetupStep);
var
  Command: String;
begin
  if CurStep <> ssPostInstall then
    Exit;
  if RegQueryStringValue(HKCU, RunKey, 'Mesh', Command) then
    if Pos('mesh-tray.exe', Lowercase(Command)) > 0 then
      RegWriteStringValue(HKCU, RunKey, 'Mesh', ExpandConstant('"{app}\mesh-tray.exe" --at-login'));
  if not MeshIsClosed() then
    SuppressibleMsgBox(OtherOpen, mbInformation, MB_OK, IDOK);
end;

// Once the user has said yes, and before anything is removed. The app knows
// which engine files it downloaded, up to 900 MB outside its own folder.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ResultCode: Integer;
begin
  if CurUninstallStep <> usUninstall then
    Exit;
  if not MeshIsClosed() then
  begin
    SuppressibleMsgBox(StillOpen, mbError, MB_OK, IDOK);
    Abort();
  end;
  Exec(ExpandConstant('{app}\mesh-tray.exe'), '--remove-engine-files', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;
