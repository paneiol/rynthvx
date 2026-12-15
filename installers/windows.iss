[Setup]
AppId=ItsPoofy.RynthVX
AppName=RynthVX
AppVersion={#AppRelease}
AppPublisher=ItsPoofy
AppSupportURL=https://github.com/ItsPoofy/rynthvx/issues
DefaultDirName={localappdata}\Programs\RynthVX
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\branding\app-icon.ico
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=RynthVX-windows-x86_64
Compression=lzma2
SolidCompression=yes
CloseApplications=no
RestartApplications=no

[Types]
Name: full; Description: "Standalone and VST3"
Name: custom; Description: "Custom"; Flags: iscustom

[Components]
Name: standalone; Description: "RynthVX standalone"; Types: full
Name: vst3; Description: "VST3 instrument and ARA plug-ins"; Types: full

[Files]
Source: "..\target\release\rynthvx.exe"; DestDir: "{app}"; Components: standalone; Flags: ignoreversion
Source: "..\target\release\std-resources\*"; DestDir: "{app}\std-resources"; Components: standalone; Flags: ignoreversion recursesubdirs
Source: "..\target\vst3\*"; DestDir: "{localappdata}\Programs\Common\VST3"; Components: vst3; Flags: ignoreversion recursesubdirs
Source: "..\LICENSE"; DestDir: "{app}"

[Icons]
Name: "{userprograms}\RynthVX"; Filename: "{app}\rynthvx.exe"; Components: standalone

[Code]
function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpSelectComponents) and (WizardSelectedComponents(False) = '') then begin
    MsgBox('Select at least one component.', mbInformation, MB_OK);
    Result := False;
  end;
end;
