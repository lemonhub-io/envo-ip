#ifndef AppVersion
  #define AppVersion "0.5.2"
#endif
#ifndef Package
  #error Package is required
#endif
#ifndef Destination
  #error Destination is required
#endif
#ifndef ChineseMessages
  #error ChineseMessages is required
#endif

[Setup]
AppId=Envo.NetworkOptimizer
AppName=Envo IP
AppVersion={#AppVersion}
AppPublisher=lemonhub-io
AppPublisherURL=https://github.com/lemonhub-io/envo-ip
DefaultDirName={localappdata}\Programs\Envo IP
DefaultGroupName=Envo IP
UninstallDisplayIcon={app}\Envo.exe
OutputDir={#Destination}
OutputBaseFilename=Envo-IP-Setup-win-x64
SetupIconFile=Assets\Envo.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "chinesesimplified"; MessagesFile: "{#ChineseMessages}"

[CustomMessages]
english.LaunchEnvo=Launch Envo IP
chinesesimplified.LaunchEnvo=启动 Envo IP

[Files]
Source: "{#Package}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Registry]
Root: HKCU; Subkey: "Software\Envo"; ValueType: string; ValueName: "InstallerLanguage"; ValueData: "{language}"; Flags: uninsdeletevalue uninsdeletekeyifempty

[InstallDelete]
Type: files; Name: "{userprograms}\Envo.lnk"; Check: IsPreviousEnvoShortcut

[Icons]
Name: "{userprograms}\Envo IP"; Filename: "{app}\Envo.exe"

[Run]
Filename: "{app}\Envo.exe"; Description: "{cm:LaunchEnvo}"; Flags: nowait postinstall skipifsilent

[Code]
function IsPreviousEnvoShortcut: Boolean;
var
  Shell, Shortcut: Variant;
  Path: String;
begin
  Result := False;
  Path := ExpandConstant('{userprograms}\Envo.lnk');
  if not FileExists(Path) then
    Exit;
  try
    Shell := CreateOleObject('WScript.Shell');
    Shortcut := Shell.CreateShortcut(Path);
    Result := CompareText(Shortcut.TargetPath, ExpandConstant('{app}\Envo.exe')) = 0;
  except
    Log('Could not inspect the previous Envo Start menu shortcut');
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if (CurUninstallStep = usUninstall) and
    RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Envo', Command) and
    (CompareText(Command, '"' + ExpandConstant('{app}\Envo.exe') + '" --tray') = 0) then
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Envo');
end;
