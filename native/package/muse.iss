; The Windows installer. `windows.mjs` passes Version, App (the folder to install) and Out.
; It's for one person's account, so Windows needs no administrator, and neither does an update.

[Setup]
; Never changes: it's how a new version finds the old one.
AppId={{1965FBD0-7D42-4B51-9BF7-C2C7BAD5007E}
AppName=Muse
AppVersion={#Version}
AppVerName=Muse {#Version}
AppPublisher=Brian Lin
AppPublisherURL=https://github.com/lindor-eng/muse-media-inspo-organizer
VersionInfoVersion={#Version}
PrivilegesRequired=lowest
DefaultDirName={autopf}\Muse
DisableDirPage=auto
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; The first with everything GPUI draws with.
MinVersion=10.0.17763
OutputDir={#Out}
OutputBaseFilename=Muse-Installer-{#Version}-x64
SetupIconFile=..\app\windows\muse.ico
UninstallDisplayIcon={app}\Muse.exe
UninstallDisplayName=Muse
WizardStyle=modern
; Muse is waited for below.
CloseApplications=no
#ifdef Quick
Compression=lzma2/fast
#else
Compression=lzma2/max
SolidCompression=yes
#endif

[Files]
Source: "{#App}\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[InstallDelete]
; What an older version had and this one doesn't.
Type: filesandordirs; Name: "{app}\resources"

[Tasks]
Name: desktop; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Icons]
Name: "{autoprograms}\Muse"; Filename: "{app}\Muse.exe"
Name: "{autodesktop}\Muse"; Filename: "{app}\Muse.exe"; Tasks: desktop

[Run]
Filename: "{app}\Muse.exe"; Description: "{cm:LaunchProgram,Muse}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\Muse.exe"; Flags: nowait; Check: Reopens

[UninstallDelete]
; Gigabytes that Muse can download again. The library stays, with the settings.
Type: filesandordirs; Name: "{userappdata}\Muse\ollama"
Type: filesandordirs; Name: "{userappdata}\Muse\ollama-download"
Type: filesandordirs; Name: "{userappdata}\Muse\ollama-models"

[Code]
const
  // What `only_one` in `odds_win.rs` holds for as long as Muse runs.
  Running = 'MuseIsRunning';

{ Muse updating itself: it has started this, and is quitting. }
function Reopens: Boolean;
var
  N: Integer;
begin
  Result := False;
  for N := 1 to ParamCount do
    if CompareText(ParamStr(N), '/REOPEN') = 0 then
      Result := True;
end;

function Closed(Silent: Boolean): Boolean;
var
  Tries: Integer;
begin
  Tries := 0;
  while CheckForMutexes(Running) and (Tries < 300) and Silent do
  begin
    Sleep(100);
    Tries := Tries + 1;
  end;
  Result := not CheckForMutexes(Running);
  while (not Result) and (not Silent) do
  begin
    if MsgBox('Muse is open. Quit it, then choose OK.', mbInformation, MB_OKCANCEL) = IDCANCEL then
      Exit;
    Result := not CheckForMutexes(Running);
  end;
end;

function InitializeSetup: Boolean;
begin
  Result := Closed(WizardSilent);
end;

function InitializeUninstall: Boolean;
begin
  Result := Closed(UninstallSilent);
end;
