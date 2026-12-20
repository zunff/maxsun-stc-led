#requires -Version 5.1
<#
Install-ADL-Pnp.ps1  (must run elevated)

Installs the official, signed Intel Alder Lake Serial IO driver packages
needed by the H610M-H V1 WIFI I2C0 path:

  iaLPSS2_I2C_ADL.inf    (I2C host controller 7ACC)
  iaLPSS2_GPIO2_ADL.inf  (LPSS GPIO, used by the STC interrupt resource)

The script uses the Maxsun-published official package
official\Intel_SerialIO_600_30.100.2131.26.zip, verifies its SHA-256,
extracts it to a temporary folder, and runs the Windows built-in pnputil.
It never modifies fan PWM, BIOS, or UEFI variables.
#>
[CmdletBinding()]
param(
    [string]$LogDir = ''
)

$ErrorActionPreference = 'Continue'
if (-not $LogDir) { $LogDir = Join-Path (Split-Path -Parent $PSScriptRoot) 'logs' }

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Host 'ERROR: Install-ADL-Pnp.ps1 must be run elevated.' -ForegroundColor Red
    exit 5
}

$root = Split-Path -Parent $PSScriptRoot
$zip = Join-Path $root 'official\Intel_SerialIO_600_30.100.2131.26.zip'
$expectedZipHash = 'CEAD1BE5C766FCE63F2CCE5762FEE17034F69B5EE2FC02BED2EEB92D188402B7'
if (-not (Test-Path -LiteralPath $zip)) {
    Write-Host "ERROR: Official Serial IO zip not found at $zip" -ForegroundColor Red
    Write-Host 'Download it from the Maxsun H610M-H V1 WIFI support page: https://www.maxsun.com.cn/2025/0603/6504.html'
    exit 2
}
$gotZipHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
if ($gotZipHash -ne $expectedZipHash) {
    Write-Host "ERROR: Serial IO zip hash mismatch: $gotZipHash" -ForegroundColor Red
    exit 3
}

New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$stamp = Get-Date -Format 'yyyyMMdd_HHmmss'
$log = Join-Path $LogDir ("adl-pnp_{0}.log" -f $stamp)
try { Start-Transcript -Path $log -Force | Out-Null } catch { Write-Host "Transcript unavailable: $($_.Exception.Message)" }

Write-Host ("Run: {0}  elevated={1}" -f (Get-Date -Format 's'), $isAdmin)
Write-Host ("Log: {0}" -f $log)
Write-Host ("Zip: {0}  SHA256 OK" -f $zip)

$tmp = Join-Path $env:TEMP ("stc-led-serialio-{0}" -f [guid]::NewGuid().ToString('N'))
$exitCode = 1

function Show-I2CState([string]$when) {
    Write-Host ''
    Write-Host ("--- I2C0 state ({0}) ---" -f $when)
    $d = Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -match '^PCI\\VEN_8086&DEV_7ACC&' } | Select-Object -First 1
    if (-not $d) { Write-Host 'I2C0 device not found'; return }
    $svc = Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_Service' -ErrorAction SilentlyContinue
    $inf = Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_DriverInfPath' -ErrorAction SilentlyContinue
    $stack = Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_Stack' -ErrorAction SilentlyContinue
    Write-Host ("Name    : {0}" -f $d.FriendlyName)
    Write-Host ("Service : '{0}'" -f $(if ($svc) { [string]$svc.Data } else { '' }))
    Write-Host ("INF     : {0}" -f $(if ($inf) { $inf.Data } else { '' }))
    Write-Host ("Stack   : {0}" -f $(if ($stack) { ($stack.Data | ForEach-Object { [string]$_ }) -join ', ' } else { '' }))
    Write-Host ("Status  : {0}" -f $d.Status)
}
function Show-Packages([string]$when) {
    Write-Host ("--- DriverStore Serial IO ADL packages ({0}) ---" -f $when)
    $pkgs = @(Get-ChildItem -LiteralPath "$env:WINDIR\System32\DriverStore\FileRepository" -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^ialpss2_(i2c|gpio2|spi|uart2)_adl\.inf_' })
    if ($pkgs.Count -eq 0) { Write-Host '(none)' } else { $pkgs | ForEach-Object { Write-Host $_.Name } }
    Write-Host ("Service iaLPSS2_I2C_ADL: {0}" -f $(if (Get-Service -Name 'iaLPSS2_I2C_ADL' -ErrorAction SilentlyContinue) { 'present' } else { 'absent' }))
}

try {
    Show-I2CState 'before'
    Show-Packages 'before'

    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    Expand-Archive -LiteralPath $zip -DestinationPath $tmp -Force
    $driverDir = Join-Path $tmp 'Intel_SerialIO_600_30.100.2131.26\production\Windows10-x64\0\Drivers\WU'
    $infI2C = Join-Path $driverDir 'iaLPSS2_I2C_ADL.inf'
    $infGPIO = Join-Path $driverDir 'iaLPSS2_GPIO2_ADL.inf'
    foreach ($f in @($infI2C, $infGPIO)) {
        if (-not (Test-Path -LiteralPath $f)) { throw "Missing official INF after extraction: $f" }
    }

    Write-Host ''
    Write-Host '=== pnputil: install iaLPSS2_I2C_ADL.inf ==='
    & "$env:WINDIR\System32\pnputil.exe" /add-driver $infI2C /install 2>&1 | ForEach-Object { Write-Host $_ }
    $codeI2C = $LASTEXITCODE
    Write-Host ("pnputil I2C exit code: {0}" -f $codeI2C)

    Write-Host ''
    Write-Host '=== pnputil: install iaLPSS2_GPIO2_ADL.inf ==='
    & "$env:WINDIR\System32\pnputil.exe" /add-driver $infGPIO /install 2>&1 | ForEach-Object { Write-Host $_ }
    $codeGPIO = $LASTEXITCODE
    Write-Host ("pnputil GPIO2 exit code: {0}" -f $codeGPIO)

    Write-Host ''
    Write-Host '=== pnputil: scan devices ==='
    & "$env:WINDIR\System32\pnputil.exe" /scan-devices 2>&1 | ForEach-Object { Write-Host $_ }
    $codeScan = $LASTEXITCODE
    Start-Sleep -Seconds 4

    Show-I2CState 'after'
    Show-Packages 'after'

    $pkgsAfter = @(Get-ChildItem -LiteralPath "$env:WINDIR\System32\DriverStore\FileRepository" -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^ialpss2_(i2c|gpio2)_adl\.inf_' } | ForEach-Object { $_.Name })
    $dAfter = Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -match '^PCI\\VEN_8086&DEV_7ACC&' } | Select-Object -First 1
    $svcAfter = ''
    if ($dAfter) { $p = Get-PnpDeviceProperty -InstanceId $dAfter.InstanceId -KeyName 'DEVPKEY_Device_Service' -ErrorAction SilentlyContinue; if ($p) { $svcAfter = [string]$p.Data } }
    $result = [ordered]@{
        timestamp = (Get-Date -Format 's')
        admin = $isAdmin
        i2cPnpUtilExit = $codeI2C
        gpioPnpUtilExit = $codeGPIO
        scanExit = $codeScan
        driverStorePackagesAfter = $pkgsAfter
        i2c0ServiceAfter = $svcAfter
        logFile = $log
    }
    $result | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $LogDir 'adl-pnp-result.json') -Encoding UTF8

    Write-Host ''
    if ($pkgsAfter.Count -gt 0) {
        Write-Host 'RESULT: ADL Serial IO package(s) are now in DriverStore. A reboot may be needed to bind/start the driver.' -ForegroundColor Green
        $exitCode = 0
    } else {
        Write-Host 'RESULT: No ADL Serial IO package found in DriverStore after pnputil. Installation failed; see log.' -ForegroundColor Red
    }
    Write-Host ("Result JSON: {0}" -f (Join-Path $LogDir 'adl-pnp-result.json'))
} catch {
    Write-Host ("ERROR: {0}" -f $_.Exception.Message) -ForegroundColor Red
} finally {
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
    try { Stop-Transcript | Out-Null } catch {}
}
exit $exitCode
