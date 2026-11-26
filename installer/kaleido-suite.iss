#define AppVersion ReadIni(SourcePath + "..\Cargo.toml", "workspace.package", "version", "")
#if AppVersion == ""
  #error No version under [workspace.package] in Cargo.toml
#endif

[Setup]
; Never change AppId: it is how a new installer finds and replaces the old install.
AppId={{9D2E4EA7-07F4-4A83-B08B-2CD528374DB0}
AppName=Kaleido Suite
AppVersion={#AppVersion}
AppPublisher=Atoma Labs
DefaultDirName={autopf}\Kaleido Suite
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#GetEnv('USERPROFILE')}\Downloads
OutputBaseFilename=KaleidoSuite-{#AppVersion}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\crates\app\assets\icon.ico
UninstallDisplayIcon={app}\KaleidoSuite.exe

[Files]
Source: "..\target\release\kaleido-suite.exe"; DestDir: "{app}"; DestName: "KaleidoSuite.exe"; Flags: ignoreversion
Source: "third-party\THIRD_PARTY_NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\third_party\ffmpeg\bin\ffmpeg.exe"; DestDir: "{app}\ffmpeg"; Flags: ignoreversion
Source: "..\third_party\ffmpeg\bin\ffprobe.exe"; DestDir: "{app}\ffmpeg"; Flags: ignoreversion
Source: "..\third_party\ffmpeg\bin\*.dll"; DestDir: "{app}\ffmpeg"; Flags: ignoreversion
Source: "..\third_party\ffmpeg\LICENSE.txt"; DestDir: "{app}\ffmpeg"; Flags: ignoreversion
Source: "..\third_party\whisper\Release\whisper-cli.exe"; DestDir: "{app}\whisper"; Flags: ignoreversion
Source: "..\third_party\whisper\Release\whisper.dll"; DestDir: "{app}\whisper"; Flags: ignoreversion
Source: "..\third_party\whisper\Release\ggml*.dll"; DestDir: "{app}\whisper"; Flags: ignoreversion
Source: "..\third_party\onnxruntime\onnxruntime.dll"; DestDir: "{app}\onnxruntime"; Flags: ignoreversion
Source: "..\third_party\onnxruntime\LICENSE"; DestDir: "{app}\onnxruntime"; Flags: ignoreversion
Source: "..\third_party\onnxruntime\ThirdPartyNotices.txt"; DestDir: "{app}\onnxruntime"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Kaleido Suite"; Filename: "{app}\KaleidoSuite.exe"

[Run]
Filename: "{app}\KaleidoSuite.exe"; Description: "{cm:LaunchProgram,Kaleido Suite}"; Flags: nowait postinstall skipifsilent
