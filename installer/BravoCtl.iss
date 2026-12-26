; BravoCtl — MSI Bravo 17 A4DDR (MS-17FK) Fan & Hardware Controller
; Inno Setup 6 Installer Script (Turkish + English)

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

#ifndef BinaryPath
  #define BinaryPath "..\dist\bravo-ctl.exe"
#endif

[Setup]
AppId={{8F4C7B62-5E19-4C8A-9D31-7A6B2F4E17FA}
AppName=BravoCtl
AppVersion={#MyAppVersion}
AppVerName=BravoCtl v{#MyAppVersion}
AppPublisher=Furkan İzgi
AppPublisherURL=https://github.com/furkan-izgi/bravo-ctl
AppSupportURL=https://github.com/furkan-izgi/bravo-ctl/issues
AppUpdatesURL=https://github.com/furkan-izgi/bravo-ctl/releases
DefaultDirName={autopf}\BravoCtl
DefaultGroupName=BravoCtl
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\bravo-ctl.exe
UninstallDisplayName=BravoCtl — MSI Bravo 17 Fan & Hardware Controller
OutputDir=Output
OutputBaseFilename=BravoCtl-Setup-v{#MyAppVersion}-x64
CloseApplications=force
RestartApplications=no
LicenseFile=..\LICENSE

[Languages]
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
turkish.driversetup=Bağımsız WINIO EC sürücüsünü ve WmiAcpi MOF desteğini yapılandır (Dragon Center gerektirmez)
english.driversetup=Configure standalone WINIO EC driver and WmiAcpi MOF support (no Dragon Center needed)
turkish.autostart=Windows açılışında sistem tepsisinde otomatik başlat (\BravoCtl görevi)
english.autostart=Start automatically in system tray at Windows logon (\BravoCtl scheduled task)
turkish.launchnow=BravoCtl arayüzünü şimdi başlat
english.launchnow=Launch BravoCtl now

[Tasks]
Name: "driversetup"; Description: "{cm:driversetup}"
Name: "autostart"; Description: "{cm:autostart}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#BinaryPath}"; DestDir: "{app}"; DestName: "bravo-ctl.exe"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\driver\KernCoreLib64.Sys"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "..\driver\msiapcfg.dll"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "..\driver\MANIFEST.json"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "..\scripts\install-autostart.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion
Source: "..\scripts\migrate-from-dragon-center.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{commonprograms}\BravoCtl"; Filename: "{app}\bravo-ctl.exe"; WorkingDir: "{app}"; IconFilename: "{app}\icon.ico"
Name: "{autodesktop}\BravoCtl"; Filename: "{app}\bravo-ctl.exe"; WorkingDir: "{app}"; IconFilename: "{app}\icon.ico"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "BravoCtl"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\bravo-ctl.exe"; Parameters: "driver-install --source-dir ""{app}\driver"""; WorkingDir: "{app}"; Tasks: driversetup; Flags: runhidden waituntilterminated
Filename: "{app}\bravo-ctl.exe"; Description: "{cm:launchnow}"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""\BravoCtl"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "DeleteBravoCtlScheduledTask"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM bravo-ctl.exe"; Flags: runhidden waituntilterminated; RunOnceId: "StopRunningBravoCtl"
Filename: "{sys}\reg.exe"; Parameters: "delete ""HKCU\Software\Microsoft\Windows\CurrentVersion\Run"" /v BravoCtl /f"; Flags: runhidden waituntilterminated; RunOnceId: "RemoveBravoCtlHkcuRun"

[Code]
procedure AppendLine(var Lines: TArrayOfString; const Line: String);
var
  Count: Integer;
begin
  Count := GetArrayLength(Lines);
  SetArrayLength(Lines, Count + 1);
  Lines[Count] := Line;
end;

procedure StopRunningBravoCtl();
var
  ResultCode: Integer;
begin
  if Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM bravo-ctl.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    if ResultCode = 0 then
    begin
      Log('Stopped running bravo-ctl.exe process; waiting for image lock release.');
      Sleep(350);
    end;
  end;
end;

procedure RegisterBravoCtlAutostart();
var
  ScriptLines: TArrayOfString;
  ScriptPath: String;
  PowerShellExe: String;
  AppDir: String;
  Params: String;
  ResultCode: Integer;
begin
  AppDir := ExpandConstant('{app}');
  ScriptPath := ExpandConstant('{tmp}\bravo_register_autostart.ps1');
  PowerShellExe := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');

  SetArrayLength(ScriptLines, 0);
  AppendLine(ScriptLines, 'param([Parameter(Mandatory = $true)][string]$InstallDir)');
  AppendLine(ScriptLines, '$ErrorActionPreference = "Stop"');
  AppendLine(ScriptLines, '$installedExe = Join-Path $InstallDir "bravo-ctl.exe"');
  AppendLine(ScriptLines, '$escapedExe = [System.Security.SecurityElement]::Escape($installedExe)');
  AppendLine(ScriptLines, '$escapedDir = [System.Security.SecurityElement]::Escape($InstallDir)');
  AppendLine(ScriptLines, '$xmlLines = @(');
  AppendLine(ScriptLines, '  "<?xml version=`"1.0`" encoding=`"UTF-16`"?>",');
  AppendLine(ScriptLines, '  "<Task version=`"1.3`" xmlns=`"http://schemas.microsoft.com/windows/2004/02/mit/task`">",');
  AppendLine(ScriptLines, '  "  <RegistrationInfo>",');
  AppendLine(ScriptLines, '  "    <Author>BravoCtl</Author>",');
  AppendLine(ScriptLines, '  "    <Description>MSI Bravo 17 A4DDR Fan &amp; Hardware Controller Autostart</Description>",');
  AppendLine(ScriptLines, '  "    <URI>\BravoCtl</URI>",');
  AppendLine(ScriptLines, '  "    <SecurityDescriptor>D:(A;;FA;;;BA)(A;;FA;;;SY)(A;;GRGX;;;BU)</SecurityDescriptor>",');
  AppendLine(ScriptLines, '  "  </RegistrationInfo>",');
  AppendLine(ScriptLines, '  "  <Principals>",');
  AppendLine(ScriptLines, '  "    <Principal id=`"Author`">",');
  AppendLine(ScriptLines, '  "      <GroupId>S-1-5-32-545</GroupId>",');
  AppendLine(ScriptLines, '  "      <RunLevel>HighestAvailable</RunLevel>",');
  AppendLine(ScriptLines, '  "    </Principal>",');
  AppendLine(ScriptLines, '  "  </Principals>",');
  AppendLine(ScriptLines, '  "  <Settings>",');
  AppendLine(ScriptLines, '  "    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>",');
  AppendLine(ScriptLines, '  "    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",');
  AppendLine(ScriptLines, '  "    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",');
  AppendLine(ScriptLines, '  "    <AllowHardTerminate>true</AllowHardTerminate>",');
  AppendLine(ScriptLines, '  "    <StartWhenAvailable>true</StartWhenAvailable>",');
  AppendLine(ScriptLines, '  "    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>",');
  AppendLine(ScriptLines, '  "    <AllowStartOnDemand>true</AllowStartOnDemand>",');
  AppendLine(ScriptLines, '  "    <Enabled>true</Enabled>",');
  AppendLine(ScriptLines, '  "    <Hidden>false</Hidden>",');
  AppendLine(ScriptLines, '  "    <RunOnlyIfIdle>false</RunOnlyIfIdle>",');
  AppendLine(ScriptLines, '  "    <IdleSettings>",');
  AppendLine(ScriptLines, '  "      <StopOnIdleEnd>false</StopOnIdleEnd>",');
  AppendLine(ScriptLines, '  "      <RestartOnIdle>false</RestartOnIdle>",');
  AppendLine(ScriptLines, '  "    </IdleSettings>",');
  AppendLine(ScriptLines, '  "    <WakeToRun>false</WakeToRun>",');
  AppendLine(ScriptLines, '  "    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",');
  AppendLine(ScriptLines, '  "    <Priority>5</Priority>",');
  AppendLine(ScriptLines, '  "    <RestartOnFailure>",');
  AppendLine(ScriptLines, '  "      <Interval>PT1M</Interval>",');
  AppendLine(ScriptLines, '  "      <Count>3</Count>",');
  AppendLine(ScriptLines, '  "    </RestartOnFailure>",');
  AppendLine(ScriptLines, '  "  </Settings>",');
  AppendLine(ScriptLines, '  "  <Triggers>",');
  AppendLine(ScriptLines, '  "    <LogonTrigger>",');
  AppendLine(ScriptLines, '  "      <Enabled>true</Enabled>",');
  AppendLine(ScriptLines, '  "    </LogonTrigger>",');
  AppendLine(ScriptLines, '  "  </Triggers>",');
  AppendLine(ScriptLines, '  "  <Actions Context=`"Author`">",');
  AppendLine(ScriptLines, '  "    <Exec>",');
  AppendLine(ScriptLines, '  "      <Command>$escapedExe</Command>",');
  AppendLine(ScriptLines, '  "      <Arguments>--minimized</Arguments>",');
  AppendLine(ScriptLines, '  "      <WorkingDirectory>$escapedDir</WorkingDirectory>",');
  AppendLine(ScriptLines, '  "    </Exec>",');
  AppendLine(ScriptLines, '  "  </Actions>",');
  AppendLine(ScriptLines, '  "</Task>"');
  AppendLine(ScriptLines, ')');
  AppendLine(ScriptLines, '$taskXml = ($xmlLines -join "`r`n") + "`r`n"');
  AppendLine(ScriptLines, '$null = & wevtutil.exe sl "Microsoft-Windows-TaskScheduler/Operational" /e:true 2>$null');
  AppendLine(ScriptLines, '$tmpXml = Join-Path $InstallDir ("bravo_ctl_autostart_{0}_{1}.xml" -f $PID, [Guid]::NewGuid().ToString("N"))');
  AppendLine(ScriptLines, '[System.IO.File]::WriteAllText($tmpXml, $taskXml, [System.Text.Encoding]::Unicode)');
  AppendLine(ScriptLines, 'try {');
  AppendLine(ScriptLines, '  $out = & schtasks.exe /Create /TN "\BravoCtl" /XML $tmpXml /F 2>&1 | Out-String');
  AppendLine(ScriptLines, '  if ($LASTEXITCODE -ne 0) {');
  AppendLine(ScriptLines, '    throw "schtasks /Create failed ($LASTEXITCODE): $out"');
  AppendLine(ScriptLines, '  }');
  AppendLine(ScriptLines, '} finally {');
  AppendLine(ScriptLines, '  Remove-Item -LiteralPath $tmpXml -Force -ErrorAction SilentlyContinue');
  AppendLine(ScriptLines, '}');
  AppendLine(ScriptLines, '$hives = Get-ChildItem -Path "Registry::HKEY_USERS" -ErrorAction SilentlyContinue');
  AppendLine(ScriptLines, 'foreach ($hive in $hives) {');
  AppendLine(ScriptLines, '  $runKey = Join-Path $hive.PSPath "Software\Microsoft\Windows\CurrentVersion\Run"');
  AppendLine(ScriptLines, '  if (Test-Path -LiteralPath $runKey) {');
  AppendLine(ScriptLines, '    $runProps = Get-ItemProperty -LiteralPath $runKey -ErrorAction SilentlyContinue');
  AppendLine(ScriptLines, '    if ($null -ne $runProps -and $null -ne $runProps.PSObject.Properties["BravoCtl"]) {');
  AppendLine(ScriptLines, '      Remove-ItemProperty -LiteralPath $runKey -Name "BravoCtl" -Force -ErrorAction SilentlyContinue');
  AppendLine(ScriptLines, '    }');
  AppendLine(ScriptLines, '  }');
  AppendLine(ScriptLines, '  $notifyRoot = Join-Path $hive.PSPath "Control Panel\NotifyIconSettings"');
  AppendLine(ScriptLines, '  if (Test-Path -LiteralPath $notifyRoot) {');
  AppendLine(ScriptLines, '    $subKeys = Get-ChildItem -LiteralPath $notifyRoot -ErrorAction SilentlyContinue');
  AppendLine(ScriptLines, '    foreach ($sk in $subKeys) {');
  AppendLine(ScriptLines, '      $props = Get-ItemProperty -LiteralPath $sk.PSPath -ErrorAction SilentlyContinue');
  AppendLine(ScriptLines, '      if ($null -eq $props) { continue }');
  AppendLine(ScriptLines, '      $exeProp = $props.PSObject.Properties["ExecutablePath"]');
  AppendLine(ScriptLines, '      $tipProp = $props.PSObject.Properties["InitialTooltip"]');
  AppendLine(ScriptLines, '      $exeVal = if ($exeProp) { [string]$exeProp.Value } else { "" }');
  AppendLine(ScriptLines, '      $tipVal = if ($tipProp) { [string]$tipProp.Value } else { "" }');
  AppendLine(ScriptLines, '      if ($exeVal -match "(?i)[\\/]bravo-ctl\.exe$" -or $tipVal -like "BravoCtl*") {');
  AppendLine(ScriptLines, '        Set-ItemProperty -LiteralPath $sk.PSPath -Name "IsPromoted" -Value 1 -Type DWord -Force -ErrorAction SilentlyContinue');
  AppendLine(ScriptLines, '      }');
  AppendLine(ScriptLines, '    }');
  AppendLine(ScriptLines, '  }');
  AppendLine(ScriptLines, '}');
  AppendLine(ScriptLines, 'Get-ChildItem -Path "C:\Users\*\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\BravoCtl.lnk" -ErrorAction SilentlyContinue |');
  AppendLine(ScriptLines, '  ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }');

  if not SaveStringsToUTF8File(ScriptPath, ScriptLines, False) then
  begin
    Log('Warning: Could not write temporary autostart registration script to ' + ScriptPath);
    Exit;
  end;

  Params := '-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + ScriptPath + '" -InstallDir "' + AppDir + '"';
  if Exec(PowerShellExe, Params, AppDir, SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    Log('Autostart registration PowerShell finished with exit code ' + IntToStr(ResultCode));
  end
  else
  begin
    Log('Warning: Failed to launch PowerShell for autostart task registration.');
  end;

  DeleteFile(ScriptPath);
end;

procedure CleanupLegacyRunKeysAllLoadedHives();
var
  PowerShellExe: String;
  Cmd: String;
  ResultCode: Integer;
begin
  RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'BravoCtl');
  PowerShellExe := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  Cmd := '-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -Command "' +
         'Get-ChildItem -Path ''Registry::HKEY_USERS'' -ErrorAction SilentlyContinue | ForEach-Object { ' +
         '$rk = Join-Path $_.PSPath ''Software\Microsoft\Windows\CurrentVersion\Run''; ' +
         'if (Test-Path -LiteralPath $rk) { Remove-ItemProperty -LiteralPath $rk -Name ''BravoCtl'' -Force -ErrorAction SilentlyContinue } }"';
  Exec(PowerShellExe, Cmd, '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  NeedsRestart := False;
  StopRunningBravoCtl();
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
  begin
    StopRunningBravoCtl();
  end
  else if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('autostart') then
    begin
      RegisterBravoCtlAutostart();
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ResultCode: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    Exec(ExpandConstant('{sys}\schtasks.exe'), '/Delete /TN "\BravoCtl" /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    StopRunningBravoCtl();
    CleanupLegacyRunKeysAllLoadedHives();
  end;
end;
