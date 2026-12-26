#Requires -Version 5.1
<#
.SYNOPSIS
  Deploys (or uninstalls) BravoCtl system-wide and configures resilient multi-user Task Scheduler autostart (\BravoCtl).
.DESCRIPTION
  Copies dist\bravo-ctl.exe to C:\Program Files\BravoCtl\bravo-ctl.exe (accessible to all local users,
  writable only by Administrators), registers the \BravoCtl logon task with
  HighestAvailable privileges, Parallel multi-session policy, battery/idle-safe flags, and 3x crash
  auto-restart, updates the All-Users Start Menu shortcut, removes duplicate HKCU\...\Run entries,
  pins the tray icon (IsPromoted=1), and launches the scheduled task immediately.
#>
[CmdletBinding()]
param(
    [switch]$DryRun,
    [switch]$Uninstall,
    [string]$StatusFile
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$InstallDir = 'C:\Program Files\BravoCtl'
$InstalledExe = Join-Path $InstallDir 'bravo-ctl.exe'
$InstalledIcon = Join-Path $InstallDir 'icon.ico'
$TaskName = '\BravoCtl'
$AllUsersShortcut = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\BravoCtl.lnk'

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Invoke-NativeCaptured {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [Parameter(Mandatory = $true)][string[]]$ArgumentList
    )
    $outputText = & {
        $ErrorActionPreference = 'Continue'
        & $FilePath @ArgumentList 2>&1 | Out-String
    }
    return [pscustomobject]@{
        ExitCode = $LASTEXITCODE
        Output   = [string]$outputText
    }
}

function Stop-RunningBravoCtl {
    $existingProcs = @(Get-Process -Name 'bravo-ctl' -ErrorAction SilentlyContinue)
    if ($existingProcs.Count -eq 0) {
        return
    }
    foreach ($proc in $existingProcs) {
        try {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        } catch {
            Write-Verbose "Stop-Process warning for PID $($proc.Id): $_"
        }
    }
    foreach ($proc in $existingProcs) {
        try {
            $null = $proc.WaitForExit(5000)
        } catch {
            Write-Verbose "WaitForExit warning for PID $($proc.Id): $_"
        }
    }
}

function Copy-FileWithRetry {
    param(
        [Parameter(Mandatory = $true)][string]$Source,
        [Parameter(Mandatory = $true)][string]$Destination,
        [int]$MaxAttempts = 8
    )
    for ($attempt = 1; $attempt -le $MaxAttempts; $attempt++) {
        try {
            Copy-Item -LiteralPath $Source -Destination $Destination -Force
            return
        } catch {
            if ($attempt -ge $MaxAttempts) {
                throw
            }
            Start-Sleep -Milliseconds 300
        }
    }
}

function Set-BravoTrayPromotedAllLoadedHives {
    $promotedKeys = New-Object System.Collections.Generic.List[string]
    $hives = Get-ChildItem -Path 'Registry::HKEY_USERS' -ErrorAction SilentlyContinue
    foreach ($hive in $hives) {
        $notifyRoot = Join-Path $hive.PSPath 'Control Panel\NotifyIconSettings'
        if (-not (Test-Path -LiteralPath $notifyRoot)) {
            continue
        }
        $subKeys = Get-ChildItem -LiteralPath $notifyRoot -ErrorAction SilentlyContinue
        foreach ($sk in $subKeys) {
            $props = Get-ItemProperty -LiteralPath $sk.PSPath -ErrorAction SilentlyContinue
            if ($null -eq $props) {
                continue
            }
            $exeProp = $props.PSObject.Properties['ExecutablePath']
            $tipProp = $props.PSObject.Properties['InitialTooltip']
            $exeVal = if ($exeProp) { [string]$exeProp.Value } else { '' }
            $tipVal = if ($tipProp) { [string]$tipProp.Value } else { '' }
            if ($exeVal -match '(?i)[\\/]bravo-ctl\.exe$' -or $tipVal -like 'BravoCtl*') {
                Set-ItemProperty -LiteralPath $sk.PSPath -Name 'IsPromoted' -Value 1 -Type DWord -Force
                $promotedKeys.Add($sk.Name)
            }
        }
    }
    return $promotedKeys.ToArray()
}

function Remove-LegacyRunKeyAllLoadedHives {
    $removedFrom = New-Object System.Collections.Generic.List[string]
    $hives = Get-ChildItem -Path 'Registry::HKEY_USERS' -ErrorAction SilentlyContinue
    foreach ($hive in $hives) {
        $runKey = Join-Path $hive.PSPath 'Software\Microsoft\Windows\CurrentVersion\Run'
        if (-not (Test-Path -LiteralPath $runKey)) {
            continue
        }
        $props = Get-ItemProperty -LiteralPath $runKey -ErrorAction SilentlyContinue
        if ($null -ne $props -and $null -ne $props.PSObject.Properties['BravoCtl']) {
            Remove-ItemProperty -LiteralPath $runKey -Name 'BravoCtl' -Force -ErrorAction SilentlyContinue
            $removedFrom.Add($runKey)
        }
    }
    return $removedFrom.ToArray()
}

$resolvedStatusFile = if ([string]::IsNullOrWhiteSpace($StatusFile)) {
    ''
} else {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($StatusFile)
}

$statusReport = [ordered]@{
    ok                 = $false
    timestamp          = (Get-Date).ToString('o')
    dry_run            = [bool]$DryRun
    uninstall          = [bool]$Uninstall
    is_admin           = (Test-IsAdministrator)
    source_exe         = ''
    installed_exe      = $InstalledExe
    sha256_match       = $false
    sha256             = ''
    task_registered    = $false
    task_started       = $false
    running_pid        = 0
    legacy_run_removed = @()
    promoted_tray_keys = @()
    shortcut_path      = $AllUsersShortcut
    error              = ''
}

try {
    if (-not $DryRun -and -not $statusReport.is_admin) {
        throw 'Administrator privileges are required to modify C:\Program Files\BravoCtl and \BravoCtl.'
    }

    if ($Uninstall) {
        if ($DryRun) {
            Write-Host "[DRY-RUN] Would delete Scheduled Task '$TaskName', stop bravo-ctl, and remove '$InstallDir' + '$AllUsersShortcut'."
            $statusReport.ok = $true
        } else {
            $delTask = Invoke-NativeCaptured -FilePath 'schtasks.exe' -ArgumentList @('/Delete', '/TN', $TaskName, '/F')
            if ($delTask.ExitCode -ne 0 -and $delTask.Output -notmatch 'ERROR: The system cannot find') {
                Write-Verbose "schtasks /Delete output: $($delTask.Output)"
            }
            Stop-RunningBravoCtl
            $statusReport.legacy_run_removed = @(Remove-LegacyRunKeyAllLoadedHives)
            Remove-Item -LiteralPath $AllUsersShortcut -Force -ErrorAction SilentlyContinue
            if (Test-Path -LiteralPath $InstallDir) {
                Remove-Item -LiteralPath $InstallDir -Recurse -Force -ErrorAction SilentlyContinue
            }
            $statusReport.ok = $true
        }
    } else {
        $repoRoot = Split-Path -Parent $PSScriptRoot
        $sourceExe = Join-Path $repoRoot 'dist\bravo-ctl.exe'
        $sourceIcon = Join-Path $repoRoot 'assets\icon.ico'

        if (-not (Test-Path -LiteralPath $sourceExe -PathType Leaf)) {
            throw "dist\bravo-ctl.exe not found at '$sourceExe'."
        }
        $statusReport.source_exe = (Resolve-Path -LiteralPath $sourceExe).Path

        $taskXml = @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>BravoCtl</Author>
    <Description>MSI Bravo 17 A4DDR Fan &amp; Hardware Controller Autostart</Description>
    <URI>\BravoCtl</URI>
    <SecurityDescriptor>D:(A;;FA;;;BA)(A;;FA;;;SY)(A;;GRGX;;;BU)</SecurityDescriptor>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <GroupId>S-1-5-32-545</GroupId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
  </Settings>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
    </LogonTrigger>
  </Triggers>
  <Actions Context="Author">
    <Exec>
      <Command>$InstalledExe</Command>
      <Arguments>--minimized</Arguments>
      <WorkingDirectory>$InstallDir</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"@

        if ($DryRun) {
            $srcHash = (Get-FileHash -LiteralPath $sourceExe -Algorithm SHA256).Hash.ToLowerInvariant()
            $statusReport.sha256 = $srcHash
            $statusReport.ok = $true
            Write-Host "[DRY-RUN] Would copy '$sourceExe' ($srcHash) -> '$InstalledExe'"
            Write-Host "[DRY-RUN] Would register Scheduled Task '$TaskName' (BUILTIN\Users, Parallel, HighestAvailable, RestartCount=3)"
        } else {
            # 1. Stop running BravoCtl instances cleanly and wait for file handles to release
            Stop-RunningBravoCtl

            # 2. Deploy binary and icon to C:\Program Files\BravoCtl
            New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
            Copy-FileWithRetry -Source $sourceExe -Destination $InstalledExe
            if (Test-Path -LiteralPath $sourceIcon -PathType Leaf) {
                Copy-FileWithRetry -Source $sourceIcon -Destination $InstalledIcon
            }

            $srcHash = (Get-FileHash -LiteralPath $sourceExe -Algorithm SHA256).Hash.ToLowerInvariant()
            $dstHash = (Get-FileHash -LiteralPath $InstalledExe -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($srcHash -ne $dstHash) {
                throw "SHA-256 mismatch after copying to '$InstalledExe' ($srcHash != $dstHash)"
            }
            $statusReport.sha256 = $dstHash
            $statusReport.sha256_match = $true

            # 3. Update All-Users Start Menu shortcut and remove duplicate per-user shortcuts
            $wsh = New-Object -ComObject WScript.Shell
            $sc = $wsh.CreateShortcut($AllUsersShortcut)
            $sc.TargetPath = $InstalledExe
            $sc.Arguments = ''
            $sc.WorkingDirectory = $InstallDir
            $sc.Description = 'MSI Bravo 17 A4DDR Fan & Hardware Controller'
            if (Test-Path -LiteralPath $InstalledIcon -PathType Leaf) {
                $sc.IconLocation = "$InstalledIcon,0"
            } else {
                $sc.IconLocation = "$InstalledExe,0"
            }
            $sc.Save()

            Get-ChildItem -Path 'C:\Users\*\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\BravoCtl.lnk' -ErrorAction SilentlyContinue |
                ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }

            # 4. Enable TaskScheduler/Operational history log (best-effort) & register \BravoCtl inside admin-protected $InstallDir
            $null = Invoke-NativeCaptured -FilePath 'wevtutil.exe' -ArgumentList @('sl', 'Microsoft-Windows-TaskScheduler/Operational', '/e:true')
            $tmpXml = Join-Path $InstallDir ("bravo_ctl_autostart_{0}_{1}.xml" -f $PID, [Guid]::NewGuid().ToString('N'))
            [System.IO.File]::WriteAllText($tmpXml, $taskXml, [System.Text.Encoding]::Unicode)
            try {
                $createRes = Invoke-NativeCaptured -FilePath 'schtasks.exe' -ArgumentList @('/Create', '/TN', $TaskName, '/XML', $tmpXml, '/F')
                if ($createRes.ExitCode -ne 0) {
                    throw "schtasks /Create failed (exit $($createRes.ExitCode)): $($createRes.Output)"
                }
                $statusReport.task_registered = $true
            } finally {
                Remove-Item -LiteralPath $tmpXml -Force -ErrorAction SilentlyContinue
            }

            # 5. Remove duplicate HKCU\...\Run BravoCtl values across loaded user hives
            $statusReport.legacy_run_removed = @(Remove-LegacyRunKeyAllLoadedHives)

            # 6. Pin existing tray icon keys, launch \BravoCtl task immediately in caller's session, then pin newly created key
            $null = Set-BravoTrayPromotedAllLoadedHives
            $runRes = Invoke-NativeCaptured -FilePath 'schtasks.exe' -ArgumentList @('/Run', '/TN', $TaskName)
            if ($runRes.ExitCode -ne 0) {
                throw "schtasks /Run failed (exit $($runRes.ExitCode)): $($runRes.Output)"
            }
            $statusReport.task_started = $true

            $mySessionId = (Get-Process -Id $PID).SessionId
            for ($attempt = 0; $attempt -lt 20; $attempt++) {
                Start-Sleep -Milliseconds 300
                $liveProc = Get-Process -Name 'bravo-ctl' -ErrorAction SilentlyContinue |
                    Where-Object { $_.SessionId -eq $mySessionId } |
                    Select-Object -First 1
                if (-not $liveProc) {
                    $liveProc = Get-Process -Name 'bravo-ctl' -ErrorAction SilentlyContinue | Select-Object -First 1
                }
                if ($liveProc) {
                    $statusReport.running_pid = $liveProc.Id
                    break
                }
            }
            Start-Sleep -Milliseconds 800
            $statusReport.promoted_tray_keys = @(Set-BravoTrayPromotedAllLoadedHives)
            $statusReport.ok = ($statusReport.running_pid -gt 0)
        }
    }
} catch {
    $statusReport.error = $_.Exception.Message
    Write-Error $_ -ErrorAction Continue
} finally {
    if (-not [string]::IsNullOrWhiteSpace($resolvedStatusFile)) {
        $json = $statusReport | ConvertTo-Json -Depth 5
        $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText($resolvedStatusFile, $json, $utf8NoBom)
    }
}

if (-not $statusReport.ok) {
    exit 1
}
exit 0
