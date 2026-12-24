; The installer. For one user, so that neither it nor an update needs an administrator.
; ISCC /DVersion=1.2.3 /DProgram=C:\path\rgit.exe /O<folder> tools\installer.iss

[Setup]
; Never change it: Windows recognises the program by it.
AppId={{7B0C2B0E-5C39-4D0B-9B57-6E0B1B8F2A41}
AppName=RGit
AppVersion={#Version}
; RGit updates itself. A version in the name would soon be wrong.
AppVerName=RGit
AppPublisher=Evgeniy Karamyshev
AppPublisherURL=https://github.com/Rakashikov/RGit
AppSupportURL=https://github.com/Rakashikov/RGit/issues
VersionInfoVersion={#Version}
PrivilegesRequired=lowest
DefaultDirName={autopf}\RGit
DisableProgramGroupPage=yes
DisableDirPage=auto
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\crates\rgit\assets\rgit.ico
UninstallDisplayIcon={app}\rgit.exe
OutputBaseFilename=RGit-Setup-x64
WizardStyle=modern
Compression=lzma2
SolidCompression=yes

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Program}"; DestDir: "{app}"; DestName: "rgit.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RGit"; Filename: "{app}\rgit.exe"; AppUserModelID: "Rakashikov.RGit"
Name: "{autodesktop}\RGit"; Filename: "{app}\rgit.exe"; AppUserModelID: "Rakashikov.RGit"; Tasks: desktopicon

[Run]
Filename: "{app}\rgit.exe"; Description: "{cm:LaunchProgram,RGit}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; What an update has put aside.
Type: files; Name: "{app}\rgit.*.old"
Type: files; Name: "{app}\rgit.*.new"
