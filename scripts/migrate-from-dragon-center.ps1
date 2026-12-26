#Requires -Version 5.1
<#
.SYNOPSIS
  Migrates MSI Bravo 17 A4DDR (MS-17FK) from Dragon Center / MSI SDK to standalone BravoCtl WINIO driver.
.DESCRIPTION
  Safely backs up and SHA-256 verifies KernCoreLib64.Sys and msiapcfg.dll, moves WINIO to
  C:\ProgramData\BravoCtl\driver\KernCoreLib64.Sys (Start=Auto), optionally uninstalls ONLY
  Micro-Star Dragon Center / MSI SDK / MSI NBFoundation Service packages (never Microsoft
  MSI Development Tools), removes surviving MSI bloat services/leftovers, preserves WINIO
  and WmiAcpi, and verifies driver + telemetry + root\WMI MSI_Event afterwards.
.PARAMETER DryRun
  Inspects and logs every planned step without modifying files, registry, services, or packages.
.PARAMETER SkipUninstall
  Skips Step 3 (MSI package and UWP uninstallation).
.PARAMETER SourceDir
  Optional explicit directory containing KernCoreLib64.Sys and msiapcfg.dll.
#>
[CmdletBinding()]
param(
    [switch]$DryRun,
    [switch]$SkipUninstall,
    [string]$SourceDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$ExpectedKernCoreSha256 = 'a3c71d0d687f41ebf3970e7e799cd8c4784557ac50d9728b62f4273f9627cffc'
$ExpectedMsiApCfgSha256 = 'd02e23490f28d7636b13d8b2a8a830c00afdc2ba8747cece9ad9a6dd95fe301f'

$KernCoreName = 'KernCoreLib64.Sys'
$MsiApCfgName = 'msiapcfg.dll'

$StandaloneDir = 'C:\ProgramData\BravoCtl\driver'
$BackupDir = Join-Path $StandaloneDir 'backup'
$SysWow64Mof = 'C:\Windows\SysWOW64\msiapcfg.dll'
$LegacyKernCore = 'C:\Program Files (x86)\MSI\MSI NBFoundation Service\KernCoreLib64.Sys'
$LegacyMsiProgramFiles = 'C:\Program Files (x86)\MSI'
$LegacyMsiProgramData = 'C:\ProgramData\MSI'

$UserModeServices = @(
    'MSI_Central_Service',
    'MSI Foundation Service',
    'MSI Sendevsvc',
    'Micro Star SCM'
)

$UserModeProcesses = @(
    'MSI.CentralServer',
    'DCv2',
    'OmApSvcBroker'
)

$BloatServices = @(
    'MSI_Central_Service',
    'MSI Foundation Service',
    'MSI Sendevsvc',
    'Micro Star SCM',
    'MSI_Companion_Service',
    'Mystic_Light_Service',
    'LightKeeperService',
    'MSIO',
    'EneTechIo',
    'NTIOLib'
)

$ProtectedServices = @('WINIO', 'WmiAcpi')
$UninstallNamePattern = '^(Dragon Center|MSI SDK|MSI NBFoundation Service)'
$UninstallExcludePattern = 'MSI Development Tools'
$UwpPackageName = '9426MICRO-STARINTERNATION.MSIGameBar'

function Write-Step {
    param([string]$Message)
    Write-Host "[migrate] $Message" -ForegroundColor Cyan
}

function Write-Ok {
    param([string]$Message)
    Write-Host "  [OK] $Message" -ForegroundColor Green
}

function Write-Warn {
    param([string]$Message)
    Write-Host "  [WARN] $Message" -ForegroundColor Yellow
}

function Write-Plan {
    param([string]$Message)
    Write-Host "  [DRY-RUN] $Message" -ForegroundColor DarkGray
}

function Assert-NotProtectedService {
    param([string]$ServiceName)
    foreach ($protected in $ProtectedServices) {
        if ($ServiceName.Equals($protected, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "SAFETY BLOCK: Refusing to stop or delete protected service '$ServiceName'."
        }
    }
}

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Normalize-ServicePath {
    param([string]$RawPath)
    if ([string]::IsNullOrWhiteSpace($RawPath)) {
        return ''
    }
    $s = $RawPath.Trim().Replace('/', '\')
    while ($true) {
        $trimmed = $s.Trim('"').Trim()
        if ($trimmed.StartsWith('\??\')) {
            $s = $trimmed.Substring(4)
        } elseif ($trimmed.StartsWith('\\?\')) {
            $s = $trimmed.Substring(4)
        } elseif ($trimmed.Length -ne $s.Length) {
            $s = $trimmed
        } else {
            break
        }
    }
    return $s.ToLowerInvariant()
}

function Resolve-VerifiedFile {
    param(
        [string]$Label,
        [string]$FileName,
        [string]$ExpectedHash,
        [string[]]$CandidateDirs,
        [string[]]$ExtraFiles
    )

    $candidates = New-Object System.Collections.Generic.List[string]
    foreach ($dir in $CandidateDirs) {
        if (-not [string]::IsNullOrWhiteSpace($dir)) {
            $candidates.Add((Join-Path $dir $FileName))
        }
    }
    foreach ($extra in $ExtraFiles) {
        if (-not [string]::IsNullOrWhiteSpace($extra)) {
            $candidates.Add($extra)
        }
    }

    $found = $null
    foreach ($path in $candidates) {
        if (Test-Path -LiteralPath $path -PathType Leaf) {
            $found = (Resolve-Path -LiteralPath $path).Path
            break
        }
    }

    if (-not $found) {
        throw "Required file missing: $Label ($FileName). Checked: $($candidates -join '; ')"
    }

    $actualHash = (Get-FileHash -LiteralPath $found -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actualHash -ne $ExpectedHash.ToLowerInvariant()) {
        throw "SHA-256 MISMATCH for $Label at '$found'. Expected: $ExpectedHash, Actual: $actualHash"
    }

    return $found
}

function Invoke-BravoCtl {
    param(
        [Parameter(Mandatory = $true)][string]$ExePath,
        [Parameter(Mandatory = $true)][string[]]$Arguments
    )

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $ExePath
    $quotedArgs = $Arguments | ForEach-Object {
        if ($_ -match '[\s"]') {
            '"' + ($_.Replace('"', '\"')) + '"'
        } else {
            $_
        }
    }
    $psi.Arguments = ($quotedArgs -join ' ')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [System.Text.Encoding]::UTF8

    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    $null = $proc.Start()
    $stdout = $proc.StandardOutput.ReadToEnd()
    $stderr = $proc.StandardError.ReadToEnd()
    $proc.WaitForExit()

    if (-not [string]::IsNullOrWhiteSpace($stdout)) {
        Write-Host $stdout.TrimEnd()
    }
    if (-not [string]::IsNullOrWhiteSpace($stderr)) {
        Write-Host $stderr.TrimEnd() -ForegroundColor DarkYellow
    }
    return $proc.ExitCode
}

function Find-BravoCtlExe {
    $repoRoot = Split-Path -Parent $PSScriptRoot
    $candidates = @(
        (Join-Path $repoRoot 'dist\bravo-ctl.exe'),
        (Join-Path $repoRoot 'target\release\bravo-ctl.exe'),
        (Join-Path $repoRoot 'target\debug\bravo-ctl.exe')
    )
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    $cmd = Get-Command 'bravo-ctl.exe' -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }
    return $null
}

function Get-UninstallMatches {
    $roots = @(
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
    )
    $matched = New-Object System.Collections.Generic.List[object]
    $skipped = New-Object System.Collections.Generic.List[object]

    foreach ($root in $roots) {
        $items = Get-ItemProperty -Path $root -ErrorAction SilentlyContinue
        foreach ($item in $items) {
            $displayProp = $item.PSObject.Properties['DisplayName']
            if (-not $displayProp -or [string]::IsNullOrWhiteSpace([string]$displayProp.Value)) {
                continue
            }
            $displayName = ([string]$displayProp.Value).Trim()
            $publisherProp = $item.PSObject.Properties['Publisher']
            $publisher = if ($publisherProp) { ([string]$publisherProp.Value).Trim() } else { '' }
            $quietProp = $item.PSObject.Properties['QuietUninstallString']
            $uninstallProp = $item.PSObject.Properties['UninstallString']
            $quietCmd = if ($quietProp) { [string]$quietProp.Value } else { '' }
            $uninstallCmd = if ($uninstallProp) { [string]$uninstallProp.Value } else { '' }

            if ($displayName -match $UninstallExcludePattern) {
                $skipped.Add([pscustomobject]@{
                    DisplayName = $displayName
                    Publisher   = $publisher
                    Reason      = 'Excluded guard (Microsoft MSI Development Tools)'
                })
                continue
            }

            if ($displayName -notmatch $UninstallNamePattern) {
                continue
            }

            if (-not [string]::IsNullOrWhiteSpace($publisher) -and $publisher -match 'Microsoft') {
                $skipped.Add([pscustomobject]@{
                    DisplayName = $displayName
                    Publisher   = $publisher
                    Reason      = 'Excluded guard (Microsoft publisher)'
                })
                continue
            }

            $matched.Add([pscustomobject]@{
                DisplayName          = $displayName
                Publisher            = $publisher
                QuietUninstallString = $quietCmd
                UninstallString      = $uninstallCmd
                PSChildName          = $item.PSChildName
            })
        }
    }

    return [pscustomobject]@{
        Matched = $matched
        Skipped = $skipped
    }
}

function Invoke-PackageUninstall {
    param([object]$Package)

    $quiet = $Package.QuietUninstallString
    $raw = $Package.UninstallString
    $cmdLine = if (-not [string]::IsNullOrWhiteSpace($quiet)) { $quiet } else { $raw }
    if ([string]::IsNullOrWhiteSpace($cmdLine)) {
        Write-Warn "No uninstall string found for '$($Package.DisplayName)'."
        return
    }

    if ($cmdLine -match '(?i)msiexec' -and $cmdLine -match '(?i)\{[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\}') {
        $guid = $Matches[0]
        $proc = Start-Process -FilePath 'msiexec.exe' -ArgumentList @('/x', $guid, '/qn', '/norestart') -Wait -PassThru
        Write-Ok "Uninstalled MSI '$($Package.DisplayName)' (exit $($proc.ExitCode))"
        return
    }

    if ($cmdLine -match '^\s*"([^"]+)"\s*(.*)$') {
        $exe = $Matches[1]
        $argText = $Matches[2].Trim()
    } else {
        $parts = $cmdLine.Trim() -split '\s+', 2
        $exe = $parts[0]
        $argText = if ($parts.Length -gt 1) { $parts[1] } else { '' }
    }

    if ([string]::IsNullOrWhiteSpace($quiet)) {
        if ($exe -match '(?i)unins\d+\.exe$') {
            $argText = "$argText /VERYSILENT /SUPPRESSMSGBOXES /NORESTART".Trim()
        } elseif ($argText -notmatch '(?i)(/s|/silent|/verysilent|/qn|/quiet)') {
            $argText = "$argText /S".Trim()
        }
    }

    if ([string]::IsNullOrWhiteSpace($argText)) {
        $proc = Start-Process -FilePath $exe -Wait -PassThru
    } else {
        $proc = Start-Process -FilePath $exe -ArgumentList $argText -Wait -PassThru
    }
    Write-Ok "Uninstalled '$($Package.DisplayName)' via '$exe' (exit $($proc.ExitCode))"
}

if (-not $DryRun -and -not (Test-IsAdministrator)) {
    throw 'Administrator privileges are required when running without -DryRun. Re-run from an elevated PowerShell prompt.'
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$stagedDriverDir = Join-Path $repoRoot 'driver'
$bravoCtlExe = Find-BravoCtlExe

if ($DryRun) {
    Write-Host '=== MSI Dragon Center -> BravoCtl Standalone Migration [DRY-RUN] ===' -ForegroundColor Magenta
} else {
    Write-Host '=== MSI Dragon Center -> BravoCtl Standalone Migration [LIVE] ===' -ForegroundColor Magenta
}

if ($bravoCtlExe) {
    Write-Ok "bravo-ctl.exe located: $bravoCtlExe"
} else {
    if ($DryRun) {
        Write-Warn 'bravo-ctl.exe not found yet; dry-run will display planned CLI invocations.'
    } else {
        throw 'bravo-ctl.exe not found in dist/, target/release/, target/debug/, or PATH.'
    }
}

# ---------------------------------------------------------------------------
# Step 1: Verify & back up KernCoreLib64.Sys and msiapcfg.dll
# ---------------------------------------------------------------------------
Write-Step 'Step 1/6: Verify and back up KernCoreLib64.Sys and msiapcfg.dll'

$candidateDirs = @($SourceDir, $stagedDriverDir, $StandaloneDir)
$kernCoreSrc = Resolve-VerifiedFile `
    -Label $KernCoreName `
    -FileName $KernCoreName `
    -ExpectedHash $ExpectedKernCoreSha256 `
    -CandidateDirs $candidateDirs `
    -ExtraFiles @($LegacyKernCore)

$msiApCfgSrc = Resolve-VerifiedFile `
    -Label $MsiApCfgName `
    -FileName $MsiApCfgName `
    -ExpectedHash $ExpectedMsiApCfgSha256 `
    -CandidateDirs $candidateDirs `
    -ExtraFiles @($SysWow64Mof)

Write-Ok "Verified $KernCoreName ($ExpectedKernCoreSha256) at: $kernCoreSrc"
Write-Ok "Verified $MsiApCfgName ($ExpectedMsiApCfgSha256) at: $msiApCfgSrc"

$backupKernCore = Join-Path $BackupDir $KernCoreName
$backupMsiApCfg = Join-Path $BackupDir $MsiApCfgName

if ($DryRun) {
    Write-Plan "Ensure backup directory '$BackupDir'"
    Write-Plan "Copy '$kernCoreSrc' -> '$backupKernCore' and re-verify SHA-256"
    Write-Plan "Copy '$msiApCfgSrc' -> '$backupMsiApCfg' and re-verify SHA-256"
    $effectiveSourceDir = Split-Path -Parent $kernCoreSrc
} else {
    New-Item -ItemType Directory -Path $StandaloneDir -Force | Out-Null
    New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null
    if (-not (Normalize-ServicePath $kernCoreSrc).Equals((Normalize-ServicePath $backupKernCore))) {
        Copy-Item -LiteralPath $kernCoreSrc -Destination $backupKernCore -Force
    }
    if (-not (Normalize-ServicePath $msiApCfgSrc).Equals((Normalize-ServicePath $backupMsiApCfg))) {
        Copy-Item -LiteralPath $msiApCfgSrc -Destination $backupMsiApCfg -Force
    }
    $null = Resolve-VerifiedFile -Label $KernCoreName -FileName $KernCoreName -ExpectedHash $ExpectedKernCoreSha256 -CandidateDirs @($BackupDir) -ExtraFiles @()
    $null = Resolve-VerifiedFile -Label $MsiApCfgName -FileName $MsiApCfgName -ExpectedHash $ExpectedMsiApCfgSha256 -CandidateDirs @($BackupDir) -ExtraFiles @()
    Write-Ok "Verified backups written to: $BackupDir"
    $effectiveSourceDir = $BackupDir
}

# ---------------------------------------------------------------------------
# Step 2: Stop MSI user-mode services/processes & move WINIO to standalone
# ---------------------------------------------------------------------------
Write-Step 'Step 2/6: Stop MSI user-mode services/processes and install standalone WINIO'

foreach ($svcName in $UserModeServices) {
    Assert-NotProtectedService -ServiceName $svcName
    $svc = Get-Service -Name $svcName -ErrorAction SilentlyContinue
    if ($null -eq $svc) {
        continue
    }
    if ($DryRun) {
        Write-Plan "Stop service '$svcName' (current status: $($svc.Status))"
    } elseif ($svc.Status -ne 'Stopped') {
        Stop-Service -Name $svcName -Force -ErrorAction SilentlyContinue
        Write-Ok "Stopped service '$svcName'"
    }
}

foreach ($procName in $UserModeProcesses) {
    $procs = Get-Process -Name $procName -ErrorAction SilentlyContinue
    if (-not $procs) {
        continue
    }
    if ($DryRun) {
        Write-Plan "Stop process '$procName' (PIDs: $(($procs | ForEach-Object { $_.Id }) -join ', '))"
    } else {
        $procs | Stop-Process -Force -ErrorAction SilentlyContinue
        Write-Ok "Stopped process '$procName'"
    }
}

if ($DryRun) {
    if ($bravoCtlExe) {
        $rc = Invoke-BravoCtl -ExePath $bravoCtlExe -Arguments @('--dry-run', 'driver-install', '--source-dir', $effectiveSourceDir)
        if ($rc -ne 0) {
            Write-Warn "bravo-ctl --dry-run driver-install exited with code $rc"
        }
    } else {
        Write-Plan "Run: bravo-ctl.exe driver-install --source-dir '$effectiveSourceDir'"
    }
} else {
    $rc = Invoke-BravoCtl -ExePath $bravoCtlExe -Arguments @('driver-install', '--source-dir', $effectiveSourceDir)
    if ($rc -ne 0) {
        throw "Step 2 failed: bravo-ctl.exe driver-install exited with code $rc"
    }
    Write-Ok 'WINIO moved to standalone path and started.'
}

# ---------------------------------------------------------------------------
# Step 3: Uninstall ONLY Micro-Star Dragon Center / SDK / NBFoundation + UWP
# ---------------------------------------------------------------------------
Write-Step 'Step 3/6: Uninstall Micro-Star Dragon Center / SDK / NBFoundation packages'

if ($SkipUninstall) {
    Write-Warn 'Skipping Step 3 because -SkipUninstall was specified.'
} else {
    $pkgResult = Get-UninstallMatches
    foreach ($skip in $pkgResult.Skipped) {
        Write-Ok "PROTECTED / SKIPPED: '$($skip.DisplayName)' [$($skip.Publisher)] -- $($skip.Reason)"
    }

    if ($pkgResult.Matched.Count -eq 0) {
        Write-Ok 'No matching Dragon Center / MSI SDK / MSI NBFoundation packages found.'
    } else {
        foreach ($pkg in $pkgResult.Matched) {
            if ($DryRun) {
                Write-Plan "Uninstall '$($pkg.DisplayName)' [$($pkg.Publisher)]"
            } else {
                Invoke-PackageUninstall -Package $pkg
            }
        }
    }

    $uwpPackages = @()
    try {
        $uwpPackages = @(Get-AppxPackage -Name $UwpPackageName -AllUsers -ErrorAction SilentlyContinue)
    } catch {
        $uwpPackages = @()
    }
    if ($uwpPackages.Count -eq 0) {
        try {
            $uwpPackages = @(Get-AppxPackage -Name $UwpPackageName -ErrorAction SilentlyContinue)
        } catch {
            $uwpPackages = @()
        }
    }
    if ($uwpPackages.Count -eq 0) {
        Write-Ok "UWP package '$UwpPackageName' not present."
    } else {
        foreach ($appx in $uwpPackages) {
            if ($DryRun) {
                Write-Plan "Remove-AppxPackage '$($appx.PackageFullName)'"
            } else {
                Remove-AppxPackage -Package $appx.PackageFullName -AllUsers -ErrorAction SilentlyContinue
                Write-Ok "Removed UWP '$($appx.PackageFullName)'"
            }
        }
    }
}

# ---------------------------------------------------------------------------
# Step 4: Clean up surviving MSI bloat services and leftover directories
# ---------------------------------------------------------------------------
Write-Step 'Step 4/6: Remove surviving MSI bloat services and leftover directories'

foreach ($svcName in $BloatServices) {
    Assert-NotProtectedService -ServiceName $svcName
    $regPath = "HKLM:\SYSTEM\CurrentControlSet\Services\$svcName"
    if (-not (Test-Path -LiteralPath $regPath)) {
        continue
    }
    if ($DryRun) {
        Write-Plan "sc.exe stop `"$svcName`" && sc.exe delete `"$svcName`""
    } else {
        $null = & sc.exe stop $svcName 2>&1
        $null = & sc.exe delete $svcName 2>&1
        if ($LASTEXITCODE -eq 0) {
            Write-Ok "Deleted bloat service '$svcName'"
        } else {
            Write-Warn "sc.exe delete '$svcName' returned exit code $LASTEXITCODE"
        }
    }
}

$expectedStandaloneBin = Normalize-ServicePath (Join-Path $StandaloneDir $KernCoreName)
$winioReg = Get-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Services\WINIO' -ErrorAction SilentlyContinue
$winioIsStandaloneNow = $false
if ($null -ne $winioReg) {
    $imgProp = $winioReg.PSObject.Properties['ImagePath']
    if ($null -ne $imgProp -and $null -ne $imgProp.Value) {
        $winioIsStandaloneNow = (Normalize-ServicePath ([string]$imgProp.Value)) -eq $expectedStandaloneBin
    }
}

foreach ($dir in @($LegacyMsiProgramFiles, $LegacyMsiProgramData)) {
    if (-not (Test-Path -LiteralPath $dir)) {
        continue
    }
    if ($DryRun) {
        Write-Plan "Remove leftover directory '$dir' (only after verifying WINIO is standalone)"
    } else {
        if ($dir -eq $LegacyMsiProgramFiles -and -not $winioIsStandaloneNow) {
            Write-Warn "Refusing to remove '$dir' because WINIO ImagePath is not yet standalone!"
            continue
        }
        Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction Continue
        Write-Ok "Removed leftover directory '$dir'"
    }
}

Write-Ok 'Protected services untouched: WINIO, WmiAcpi'

# ---------------------------------------------------------------------------
# Step 5: Re-run bravo-ctl driver-install to guarantee post-uninstall survival
# ---------------------------------------------------------------------------
Write-Step 'Step 5/6: Re-verify and enforce standalone WINIO + SysWOW64 msiapcfg.dll'

if ($DryRun) {
    Write-Plan "Re-run: bravo-ctl.exe driver-install --source-dir '$effectiveSourceDir'"
} else {
    $rc = Invoke-BravoCtl -ExePath $bravoCtlExe -Arguments @('driver-install', '--source-dir', $effectiveSourceDir)
    if ($rc -ne 0) {
        throw "Step 5 failed: post-uninstall driver-install exited with code $rc"
    }
    Write-Ok 'Standalone WINIO, SysWOW64\msiapcfg.dll, and WmiAcpi\MofImagePath confirmed.'
}

# ---------------------------------------------------------------------------
# Step 6: Verify driver-status, bravo-ctl --dry-run status, and MSI_Event WMI
# ---------------------------------------------------------------------------
Write-Step 'Step 6/6: Verify driver-status, controller dry-run status, and root\WMI MSI_Event'

if ($bravoCtlExe) {
    $rc = Invoke-BravoCtl -ExePath $bravoCtlExe -Arguments @('driver-status')
    if ($rc -ne 0) {
        Write-Warn "bravo-ctl driver-status exited with code $rc"
    }
    $rc = Invoke-BravoCtl -ExePath $bravoCtlExe -Arguments @('--dry-run', 'status')
    if ($rc -ne 0) {
        Write-Warn "bravo-ctl --dry-run status exited with code $rc"
    }
} else {
    Write-Plan 'Run: bravo-ctl.exe driver-status'
    Write-Plan 'Run: bravo-ctl.exe --dry-run status'
}

$msiEventClass = Get-CimClass -Namespace 'root\WMI' -ClassName 'MSI_Event' -ErrorAction SilentlyContinue
if ($null -ne $msiEventClass) {
    Write-Ok 'root\WMI MSI_Event class is present.'
} else {
    Write-Warn 'root\WMI MSI_Event class was not found (verify WmiAcpi\MofImagePath and msiapcfg.dll).'
}

if ($DryRun) {
    Write-Host '=== Dry-run complete. No system changes were made. ===' -ForegroundColor Green
} else {
    Write-Host '=== Migration complete. Reboot is recommended to verify Start=Auto WINIO boot. ===' -ForegroundColor Green
}
