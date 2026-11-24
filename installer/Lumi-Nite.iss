; The Lumi-Nite installer (Inno Setup 6). Built by scripts\build_windows.ps1 after the app folder:
;   ISCC /DAppVersion=0.1.0 installer\Lumi-Nite.iss   ->   dist\Lumi-Nite-Setup-0.1.0.exe
;
; One file, no admin rights: installs for the current user (by default under %LOCALAPPDATA%\Programs\Lumi-Nite; the
; folder page always shows, so it can go anywhere the user can write), adds Start menu
; (and optionally desktop) shortcuts, makes sure the Microsoft Edge WebView2 runtime the window needs is present
; (downloading Microsoft's own small installer if it is not), and starts the app. The companion's data lives in
; %APPDATA%\LumiNite and is kept across upgrades; uninstalling asks before deleting it.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6B0C1B0E-3A5C-4E0B-9C55-1D0F7C2E9A41}
AppName=Lumi-Nite
AppVersion={#AppVersion}
AppPublisher=Chewyb27
AppPublisherURL=https://github.com/Chewyb27/Lumi-Nite
DefaultDirName={localappdata}\Programs\Lumi-Nite
DefaultGroupName=Lumi-Nite
DisableProgramGroupPage=yes
DisableDirPage=no
SetupIconFile=..\assets\icon\lumi-nite.ico
DisableWelcomePage=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=Lumi-Nite-Setup-{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\Lumi-Nite.exe
UninstallDisplayName=Lumi-Nite
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
WelcomeLabel2=This installs [name/ver] for you only -- no administrator password is needed.%n%nNext you choose where the app goes. When Lumi-Nite first starts, it asks where your companion's data and the (optional, large) voice files should go.
FinishedLabel=Lumi-Nite is installed. It will walk you through naming your companion and adding a free key for its brain.

[Tasks]
Name: "desktopicon"; Description: "Put a shortcut on the desktop"; GroupDescription: "Shortcuts:"

[Files]
Source: "..\dist\Lumi-Nite\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion

[Icons]
Name: "{group}\Lumi-Nite"; Filename: "{app}\Lumi-Nite.exe"
Name: "{group}\Uninstall Lumi-Nite"; Filename: "{uninstallexe}"
Name: "{userdesktop}\Lumi-Nite"; Filename: "{app}\Lumi-Nite.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Lumi-Nite.exe"; Description: "Start Lumi-Nite"; Flags: nowait postinstall skipifsilent
; an update from inside the app runs this silently with /RELAUNCH: Lumi-Nite opens again when it's done
Filename: "{app}\Lumi-Nite.exe"; Flags: nowait; Check: WantRelaunch

[Code]
function WantRelaunch(): Boolean;
var
  i: Integer;
begin
  Result := False;
  for i := 1 to ParamCount do
    if CompareText(ParamStr(i), '/RELAUNCH') = 0 then
      Result := True;
end;

const
  WebView2Guid = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  WebView2Url = 'https://go.microsoft.com/fwlink/p/?LinkId=2124703';

var
  DownloadPage: TDownloadWizardPage;

function VersionPresent(Root: Integer; Key: String): Boolean;
var
  V: String;
begin
  Result := RegQueryStringValue(Root, Key, 'pv', V) and (V <> '') and (V <> '0.0.0.0');
end;

function WebView2Installed: Boolean;
begin
  Result := VersionPresent(HKLM, 'SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\' + WebView2Guid)
    or VersionPresent(HKLM, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\' + WebView2Guid)
    or VersionPresent(HKCU, 'Software\Microsoft\EdgeUpdate\Clients\' + WebView2Guid);
end;

procedure InitializeWizard;
begin
  DownloadPage := CreateDownloadPage('Getting one thing Lumi-Nite needs',
    'Downloading Microsoft Edge WebView2, which draws the Lumi-Nite window.', nil);
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Code: Integer;
begin
  Result := True;
  if (CurPageID = wpReady) and not WebView2Installed then begin
    DownloadPage.Clear;
    DownloadPage.Add(WebView2Url, 'MicrosoftEdgeWebview2Setup.exe', '');
    DownloadPage.Show;
    try
      try
        DownloadPage.Download;
        if not Exec(ExpandConstant('{tmp}\MicrosoftEdgeWebview2Setup.exe'), '/silent /install', '', SW_HIDE,
                    ewWaitUntilTerminated, Code) or (Code <> 0) then
          MsgBox('Microsoft Edge WebView2 could not be installed automatically. Lumi-Nite will still be installed; '
            + 'if its window does not open, install WebView2 from' + #13#10 + WebView2Url + #13#10
            + 'and start Lumi-Nite again.', mbInformation, MB_OK);
      except
        MsgBox('Microsoft Edge WebView2 could not be downloaded (is the internet connected?). Lumi-Nite will still be '
          + 'installed; if its window does not open, install WebView2 from' + #13#10 + WebView2Url + #13#10
          + 'and start Lumi-Nite again.', mbInformation, MB_OK);
      end;
    finally
      DownloadPage.Hide;
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    if DirExists(ExpandConstant('{userappdata}\LumiNite')) or DirExists(ExpandConstant('{localappdata}\LumiNite')) then
      if MsgBox('Also delete your companion''s memories, settings and downloaded voice files?' + #13#10 + #13#10
        + 'Choose No to keep them for a later reinstall. (Folders you chose yourself in Settings -> Storage are left '
        + 'alone; delete those by hand if you want them gone.)', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        DelTree(ExpandConstant('{userappdata}\LumiNite'), True, True, True);
        DelTree(ExpandConstant('{localappdata}\LumiNite'), True, True, True);
      end;
end;
