#ifndef AppVersion
  #define AppVersion "0.5.1"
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
AppName=Envo
AppVersion={#AppVersion}
AppPublisher=lemonhub-io
AppPublisherURL=https://github.com/lemonhub-io/envo
DefaultDirName={localappdata}\Programs\Envo
DefaultGroupName=Envo
UninstallDisplayIcon={app}\Envo.exe
OutputDir={#Destination}
OutputBaseFilename=Envo-Setup-win-x64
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
english.LaunchEnvo=Launch Envo
chinesesimplified.LaunchEnvo=启动 Envo

[Files]
Source: "{#Package}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Registry]
Root: HKCU; Subkey: "Software\Envo"; ValueType: string; ValueName: "InstallerLanguage"; ValueData: "{language}"; Flags: uninsdeletevalue uninsdeletekeyifempty

[Icons]
Name: "{userprograms}\Envo"; Filename: "{app}\Envo.exe"

[Run]
Filename: "{app}\Envo.exe"; Description: "{cm:LaunchEnvo}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if (CurUninstallStep = usUninstall) and
    RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Envo', Command) and
    (CompareText(Command, '"' + ExpandConstant('{app}\Envo.exe') + '" --tray') = 0) then
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Envo');
end;
