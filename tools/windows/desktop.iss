[Setup]
AppId={#ProductId}
AppName={#ProductName}
AppVersion={#ProductVersion}
AppPublisher=gloridifice
AppPublisherURL=https://github.com/gloridifice/e-agent
DefaultDirName={localappdata}\Programs\{#ProductName}
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DisableProgramGroupPage=yes
DisableDirPage=no
UninstallDisplayIcon={app}\e-desktop.exe
SetupIconFile=..\..\crates\e-desktop\assets\e.ico
OutputBaseFilename={#OutputStem}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=no
RestartApplications=no
ChangesEnvironment=yes

[Tasks]
Name: desktopicon; Description: "Create a &desktop shortcut"; Flags: unchecked
Name: addpath; Description: "Add the installation folder to the current user's &PATH"; Flags: unchecked

[Files]
Source: "{#Payload}\*.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Payload}\vcruntime140.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Payload}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion

[InstallDelete]
Type: files; Name: "{app}\voice-bundle\e-voice-whisper-v1-windows-x64.exe"
Type: files; Name: "{app}\voice-bundle\e-voice-sensevoice-v1-windows-x64.exe"
Type: files; Name: "{app}\voice-bundle\latest.json"
Type: files; Name: "{app}\voice-bundle\latest.json.sig"
Type: dirifempty; Name: "{app}\voice-bundle"

[Icons]
Name: "{autoprograms}\{#ProductName}"; Filename: "{app}\e-desktop.exe"; WorkingDir: "{userdocs}"
Name: "{autodesktop}\{#ProductName}"; Filename: "{app}\e-desktop.exe"; WorkingDir: "{userdocs}"; Tasks: desktopicon

[Run]
; Direct Setup children can fail to launch CLIs through Scoop junctions.
Filename: "{win}\explorer.exe"; Parameters: """{autoprograms}\{#ProductName}.lnk"""; Description: "Launch {#ProductName}"; Flags: nowait postinstall skipifsilent

[Code]
const
  OwnerKey = 'Software\gloridifice\{#ProductName}';

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Names: TArrayOfString;
  FileName, InstalledDir: String;
  I: Integer;
  Stream: TFileStream;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\portable.bundle')) or FileExists(ExpandConstant('{app}\portable.flag')) then begin
    Result := 'Choose a different folder from the portable edition.';
    exit;
  end;
  if WizardIsTaskSelected('addpath') and (Pos(';', ExpandConstant('{app}')) <> 0) then begin
    Result := 'A folder added to PATH must not contain a semicolon.';
    exit;
  end;
  InstalledDir := '';
  RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#ProductId}_is1', 'InstallLocation', InstalledDir);
  if (InstalledDir <> '') and (CompareText(RemoveBackslashUnlessRoot(InstalledDir), ExpandConstant('{app}')) <> 0) then begin
    Result := 'Upgrade in the existing installation folder or uninstall the previous copy first.';
    exit;
  end;
  Names := StringSplit('e-desktop.exe;e-server.exe;e.exe;e-updater.exe;e-voice-whisper.exe;e-voice-sensevoice.exe;vcruntime140.dll', [';'], stAll);
  for I := 0 to GetArrayLength(Names) - 1 do begin
    FileName := ExpandConstant('{app}\') + Names[I];
    if FileExists(FileName) then begin
      if InstalledDir = '' then begin
        Result := 'Choose a folder that does not contain another installation of e.';
        exit;
      end;
      try
        Stream := TFileStream.Create(FileName, fmOpenReadWrite or fmShareExclusive);
        Stream.Free;
      except
        Result := 'Close e Desktop, e and e-server before upgrading. In use: ' + FileName;
        exit;
      end;
    end;
  end;
end;

procedure SetPathEntry(Add: Boolean);
var
  OldPath, Folder, Current, Owned: String;
  Entries: TArrayOfString;
  I, J: Integer;
begin
  Folder := ExpandConstant('{app}');
  if not Add then begin
    if not RegQueryStringValue(HKCU, OwnerKey, 'PathEntry', Owned) or (CompareText(Owned, Folder) <> 0) then exit;
  end;
  OldPath := '';
  if RegValueExists(HKCU, 'Environment', 'Path') and not RegQueryStringValue(HKCU, 'Environment', 'Path', OldPath) then exit;
  Entries := StringSplit(OldPath, [';'], stAll);
  Current := OldPath;
  for I := GetArrayLength(Entries) - 1 downto 0 do begin
    if CompareText(RemoveBackslashUnlessRoot(Trim(Entries[I])), Folder) = 0 then begin
      if Add then exit;
      for J := I to GetArrayLength(Entries) - 2 do Entries[J] := Entries[J + 1];
      SetArrayLength(Entries, GetArrayLength(Entries) - 1);
      Current := StringJoin(';', Entries);
      break;
    end;
  end;
  if Add then begin
    Current := OldPath;
    if Current <> '' then Current := Current + ';';
    Current := Current + Folder;
  end;
  if not RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Current) then exit;
  if Add then RegWriteStringValue(HKCU, OwnerKey, 'PathEntry', Folder)
  else RegDeleteValue(HKCU, OwnerKey, 'PathEntry');
end;

procedure CurStepChanged(Step: TSetupStep);
begin
  if Step = ssPostInstall then SetPathEntry(WizardIsTaskSelected('addpath'));
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then SetPathEntry(False);
end;
