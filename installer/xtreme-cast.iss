; Xtreme Cast installer (Inno Setup 6). Build with:
;   ISCC.exe /DAppVersion=X.Y.Z installer\xtreme-cast.iss
; (dist\XtremeCast-Studio-X.Y.Z.exe must exist; the setup goes to dist\XtremeCast-Setup-X.Y.Z.exe).
; Installs per-user (no admin prompt) into %LOCALAPPDATA%\Programs\Xtreme Cast, so the app's own updater
; can replace XtremeCast.exe in place. Your scenes and settings in %APPDATA%\Xtreme Cast are kept, on
; updates and on uninstall; the streaming engine downloads there the first time you go live.

#ifndef AppVersion
  #error Pass the version: ISCC /DAppVersion=X.Y.Z xtreme-cast.iss
#endif
#define AppName "Xtreme Cast"

[Setup]
AppId={{0FA70155-404D-442C-931D-382CDF1E69A2}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Atlas
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=XtremeCast-Setup-{#AppVersion}
SetupIconFile=..\assets\icon\xtreme-cast.ico
; What Xtreme Cast connects to and how to turn the update check off, shown before installing.
InfoBeforeFile=privacy.txt
UninstallDisplayIcon={app}\XtremeCast.exe
UninstallDisplayName={#AppName}
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
UsePreviousAppDir=no
UsePreviousGroup=no
CloseApplications=force
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"

[Files]
Source: "..\dist\XtremeCast-Studio-{#AppVersion}.exe"; DestDir: "{app}"; DestName: "XtremeCast.exe"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\XtremeCast.exe"
Name: "{group}\Uninstall {#AppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\XtremeCast.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\XtremeCast.exe"; Description: "Start Xtreme Cast"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; The app folder only (with its window's data and the updater's leftovers), never your scenes in %APPDATA%.
Type: filesandordirs; Name: "{app}"

[Code]
{ Close a running Xtreme Cast (and the helpers it started) and wait until it has exited: taskkill returns
  128 once no such process is left. Before installing (an update replaces its file) and before uninstalling
  (Windows can't delete a running program, so its folder was left behind). }
procedure CloseApp;
var
  I, Code: Integer;
begin
  for I := 1 to 20 do
  begin
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /t /im XtremeCast.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
    if Code = 128 then break;
    Sleep(500);
  end;
  Sleep(500);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  CloseApp;
  Result := '';
end;

function InitializeUninstall: Boolean;
begin
  CloseApp;
  Result := True;
end;
