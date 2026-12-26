param(
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$CargoArgs
)

$ErrorActionPreference = 'Stop'

$candidateVcVars = @(
    'C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat',
    'C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvars64.bat',
    'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat',
    'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat'
)

$vcvars = $candidateVcVars | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $vcvars) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path -LiteralPath $vswhere) {
        $installPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | Select-Object -First 1
        if ($installPath) {
            $probed = Join-Path $installPath 'VC\Auxiliary\Build\vcvars64.bat'
            if (Test-Path -LiteralPath $probed) {
                $vcvars = $probed
            }
        }
    }
}

if (-not $vcvars) {
    throw 'vcvars64.bat not found via standard Visual Studio paths or vswhere.exe'
}

$dump = & cmd.exe /d /s /c "`"$vcvars`" >nul 2>&1 && set"
if ($LASTEXITCODE -ne 0) {
    throw "vcvars64.bat failed with exit code $LASTEXITCODE"
}

foreach ($line in $dump) {
    if ($line -match '^([^=]+)=(.*)$') {
        $name = $Matches[1]
        $value = $Matches[2]
        if ($name -in @('PATH', 'INCLUDE', 'LIB', 'LIBPATH', 'WindowsSdkDir', 'WindowsSDKVersion', 'VCToolsInstallDir', 'VCINSTALLDIR', 'UniversalCRTSdkDir', 'UCRTVersion', 'TEMP', 'TMP')) {
            [System.Environment]::SetEnvironmentVariable($name, $value, 'Process')
        }
    }
}

$projectRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
    if (Test-Path -LiteralPath 'D:\') {
        $env:CARGO_TARGET_DIR = 'D:\CargoTarget\bravo-ctl'
    } else {
        $env:CARGO_TARGET_DIR = Join-Path $projectRoot 'target'
    }
}
if (-not (Test-Path -LiteralPath $env:CARGO_TARGET_DIR)) {
    New-Item -ItemType Directory -Force -Path $env:CARGO_TARGET_DIR | Out-Null
}

Push-Location $projectRoot
$prevPref = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
try {
    & cargo @CargoArgs 2>&1 | ForEach-Object { "$_" }
    $code = $LASTEXITCODE
} finally {
    $ErrorActionPreference = $prevPref
    Pop-Location
}
exit $code
