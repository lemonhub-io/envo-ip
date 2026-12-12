#ifndef AppVersion
  #define AppVersion "0.5.3"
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
Source: "{#Package}\engine\envo.exe"; DestDir: "{app}\engine"; Flags: ignoreversion
Source: "{#Package}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs; Excludes: "engine\*"

[Registry]
Root: HKCU; Subkey: "Software\Envo"; ValueType: string; ValueName: "InstallerLanguage"; ValueData: "{language}"; Flags: uninsdeletevalue uninsdeletekeyifempty

[InstallDelete]
Type: files; Name: "{userprograms}\Envo.lnk"; Check: IsUpgradeInPlace

[Icons]
Name: "{userprograms}\Envo IP"; Filename: "{app}\Envo.exe"

[Run]
Filename: "{app}\Envo.exe"; Description: "{cm:LaunchEnvo}"; Flags: nowait postinstall skipifsilent

[Code]
function IsUpgradeInPlace: Boolean;
var
  PreviousDirectory: String;
begin
  Result :=
    RegQueryStringValue(
      HKCU,
      'Software\Microsoft\Windows\CurrentVersion\Uninstall\Envo.NetworkOptimizer_is1',
      'Inno Setup: App Path',
      PreviousDirectory) and
    PathSame(PreviousDirectory, ExpandConstant('{app}'));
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
