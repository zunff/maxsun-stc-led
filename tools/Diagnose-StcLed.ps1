#requires -Version 5.1
<#
Diagnose-StcLed.ps1
Read-only diagnostics for the Maxsun STC MCU motherboard ARGB path.
Works without elevation, but reads the StcArgbSetup UEFI variable only when
run from an elevated PowerShell.

Usage:
  powershell -ExecutionPolicy Bypass -File .\tools\Diagnose-StcLed.ps1
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Continue'

function Write-Section([string]$text) {
    Write-Host ''
    Write-Host "=== $text ===" -ForegroundColor Cyan
}
function Write-Ok([string]$text)   { Write-Host "[ OK ] $text" -ForegroundColor Green }
function Write-Warn([string]$text) { Write-Host "[WARN] $text" -ForegroundColor Yellow }
function Write-Bad([string]$text)  { Write-Host "[FAIL] $text" -ForegroundColor Red }

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class StcNativeProbe {
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr sec, uint disp, uint flags, IntPtr templ);
    [DllImport("kernel32.dll")]
    private static extern bool CloseHandle(IntPtr h);
    public static int OpenError(string path) {
        IntPtr h = CreateFileW(path, 0xC0000000u, 0u, IntPtr.Zero, 3u, 0x40000000u, IntPtr.Zero);
        if (h == new IntPtr(-1)) return Marshal.GetLastWin32Error();
        CloseHandle(h);
        return 0;
    }
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern uint GetFirmwareEnvironmentVariableExW(string name, string guid, byte[] buffer, uint size, out uint attrs);
    public static int ReadFirmwareVar(string name, string guid, out byte[] data, out uint attrs) {
        attrs = 0; data = null;
        uint n = GetFirmwareEnvironmentVariableExW(name, guid, null, 0, out attrs);
        int err = Marshal.GetLastWin32Error();
        if (n == 0) return err == 0 ? 1 : err;
        data = new byte[n];
        uint got = GetFirmwareEnvironmentVariableExW(name, guid, data, n, out attrs);
        err = Marshal.GetLastWin32Error();
        if (got == 0) return err == 0 ? 1 : err;
        Array.Resize(ref data, (int)got);
        return 0;
    }
}
'@ -ErrorAction Stop

$problems = New-Object System.Collections.Generic.List[string]

Write-Section 'System'
try {
    $cs = Get-CimInstance Win32_ComputerSystem
    $bios = Get-CimInstance Win32_BIOS
    Write-Host ("Model : {0} {1}" -f $cs.Manufacturer, $cs.Model)
    Write-Host ("BIOS  : {0}  ({1})" -f $bios.SMBIOSBIOSVersion, $bios.ReleaseDate)
} catch { Write-Warn "Could not query system information: $($_.Exception.Message)" }
Write-Host ("User  : {0}  elevated={1}" -f [Security.Principal.WindowsIdentity]::GetCurrent().Name, $isAdmin)

Write-Section '1. ACPI device ACPI\STC0001 / ACPI\MXLC0001'
$acpiDevices = @(Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -match '^ACPI\\(STC0001|MXLC0001)\\' })
if ($acpiDevices.Count -gt 0) {
    foreach ($d in $acpiDevices) {
        Write-Ok ("{0}  status={1} present={2} problem={3}" -f $d.InstanceId, $d.Status, $d.Present, $d.Problem)
    }
} else {
    Write-Bad 'No ACPI\STC0001 (or ACPI\MXLC0001) PnP device. The STCARGB SSDT is not in the running ACPI namespace, so StcMcuI2cDriver cannot bind.'
    $problems.Add('acpi-device')
}

Write-Section '2. Maxsun STC kernel driver package and service'
$pkg = @(Get-ChildItem -LiteralPath "$env:WINDIR\System32\DriverStore\FileRepository" -Directory -Filter 'stcmcui2cdriver.inf_*' -ErrorAction SilentlyContinue)
if ($pkg.Count -gt 0) {
    Write-Ok ("DriverStore package present: {0}" -f ($pkg | Select-Object -First 1).FullName)
} else {
    Write-Warn 'STC driver package is not in DriverStore. Run STC_LED_Controller.zip (STC_LED_Controller_v1.5.exe) from the Maxsun support page as administrator.'
    $problems.Add('stc-driver-package')
}
$stcSvc = @(Get-CimInstance Win32_SystemDriver -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^StcMcuI2cDriver$' })
if ($stcSvc.Count -gt 0) {
    $s = $stcSvc[0]
    if ($s.State -eq 'Running') { Write-Ok ("StcMcuI2cDriver service is running ({0})" -f $s.PathName) }
    else { Write-Warn ("StcMcuI2cDriver exists but state={0} start={1}; it only loads when ACPI\STC0001 exists." -f $s.State, $s.StartMode) }
} else {
    Write-Warn 'No StcMcuI2cDriver service is registered right now. That is expected while ACPI\STC0001 is absent (the INF is a PnP function driver).'
}

Write-Section '3. Device paths \\.\STC0001 and \\.\MXLC0001'
$anyPath = $false
foreach ($p in @('\\.\STC0001', '\\.\MXLC0001')) {
    $e = [StcNativeProbe]::OpenError($p)
    if ($e -eq 0) { Write-Ok ("{0} can be opened (Win32=0)" -f $p); $anyPath = $true }
    elseif ($e -eq 5) { Write-Warn ("{0} exists or is protected (Win32=5 access denied). Try an elevated prompt / MaxsunSync2." -f $p); $anyPath = $true }
    elseif ($e -eq 2) { Write-Bad ("{0} does not exist (Win32=2)" -f $p) }
    else { Write-Warn ("{0} open result Win32={1}" -f $p, $e) }
}
if (-not $anyPath) { $problems.Add('device-path') }

Write-Section '4. Intel LPSS I2C0 controller (the STC MCU is on I2C0 at 0x43)'
$i2c0 = Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -match '^PCI\\VEN_8086&DEV_7ACC&' } | Select-Object -First 1
if ($i2c0) {
    Write-Host ("InstanceId: {0}" -f $i2c0.InstanceId)
    Write-Host ("Name      : {0}" -f $i2c0.FriendlyName)
    $svcProp = Get-PnpDeviceProperty -InstanceId $i2c0.InstanceId -KeyName 'DEVPKEY_Device_Service' -ErrorAction SilentlyContinue
    $stackProp = Get-PnpDeviceProperty -InstanceId $i2c0.InstanceId -KeyName 'DEVPKEY_Device_Stack' -ErrorAction SilentlyContinue
    $infProp = Get-PnpDeviceProperty -InstanceId $i2c0.InstanceId -KeyName 'DEVPKEY_Device_DriverInfPath' -ErrorAction SilentlyContinue
    $svc = if ($svcProp) { [string]$svcProp.Data } else { '' }
    Write-Host ("Service   : '{0}'" -f $svc)
    if ($infProp) { Write-Host ("Driver INF: {0}" -f $infProp.Data) }
    if ($stackProp) { Write-Host ("Stack     : {0}" -f (($stackProp.Data | ForEach-Object { [string]$_ }) -join ', ')) }
    if ($svc -eq 'iaLPSS2_I2C_ADL') {
        $adlSvc = Get-Service -Name 'iaLPSS2_I2C_ADL' -ErrorAction SilentlyContinue
        if ($adlSvc -and $adlSvc.Status -eq 'Running') { Write-Ok 'Intel Serial IO I2C ADL driver is bound and running.' }
        else { Write-Warn ("iaLPSS2_I2C_ADL is bound but service status is {0}." -f $(if ($adlSvc) { $adlSvc.Status } else { 'missing' })) }
    } else {
        Write-Bad ("I2C0 is NOT bound to Intel Serial IO driver iaLPSS2_I2C_ADL (current service='{0}'). It is probably on Intel's null placeholder AlderLakePCH-SSystemLPSS.inf. Install the official Serial IO driver and reboot." -f $svc)
        $problems.Add('serialio')
    }
    $adlPkg = @(Get-ChildItem -LiteralPath "$env:WINDIR\System32\DriverStore\FileRepository" -Directory -Filter 'ialpss2_i2c_adl.inf_*' -ErrorAction SilentlyContinue)
    if ($adlPkg.Count -gt 0) { Write-Host ("ADL I2C DriverStore package: {0}" -f ($adlPkg | Select-Object -First 1).FullName) }
    else { Write-Warn 'No ialpss2_i2c_adl.inf_* package in DriverStore.' }
} else {
    Write-Warn 'Could not find PCI\VEN_8086&DEV_7ACC (I2C0) on this machine.'
}

Write-Section '5. StcArgbSetup UEFI variable (reverse-engineered offset 0x15)'
$guid = '{2953F4A5-230C-46E9-8920-F002256FD9CA}'
[byte[]]$varData = $null
[uint32]$varAttrs = 0
$varErr = [StcNativeProbe]::ReadFirmwareVar('StcArgbSetup', $guid, [ref]$varData, [ref]$varAttrs)
if ($varErr -eq 0) {
    $hex = ($varData | ForEach-Object { $_.ToString('X2') }) -join ' '
    Write-Host ("Attributes: 0x{0:X}  Length: {1}" -f $varAttrs, $varData.Length)
    Write-Host ("Data: {0}" -f $hex)
    if ($varData.Length -ge 0x16) {
        Write-Host ("offset 0x15 (candidate External Control flag): {0}" -f $varData[0x15])
        Write-Host ("offset 0x0F (MCU Firmware Auto Update)          : {0}" -f $varData[0x0F])
        Write-Host ("offset 0x10 (driver-written MCU version flag)   : {0}" -f $varData[0x10])
        Write-Host ("offset 0x13/0x14 (LED numbers)                  : {0} / {1}" -f $varData[0x13], $varData[0x14])
    } else { Write-Warn 'Unexpected StcArgbSetup length (expected 0x16 bytes).' }
} elseif ($varErr -eq 1314) {
    Write-Warn 'Reading UEFI variables needs an elevated PowerShell (Win32=1314). Re-run as administrator to inspect StcArgbSetup.'
} else {
    Write-Warn ("Could not read StcArgbSetup UEFI variable (Win32={0})." -f $varErr)
}

Write-Section '6. MaxsunSync2 installation'
$appExe = Join-Path ${env:ProgramFiles(x86)} 'Maxsun\MaxsunSync2\MaxsunSync2.exe'
if (Test-Path -LiteralPath $appExe) { Write-Ok "MaxsunSync2 executable present: $appExe" }
else {
    Write-Warn "MaxsunSync2.exe is missing at the registered install path ($appExe). The uninstall registry entries and scheduled task still exist, so reinstall the latest official MaxsunSync2."
    $problems.Add('maxsunsync2-files')
}
$appLog = Join-Path $env:ProgramData 'Maxsun\MaxsunSync2\L\app.log'
if (Test-Path -LiteralPath $appLog) {
    Write-Host ("Last MaxsunSync2 log: {0}" -f $appLog)
    Get-Content -LiteralPath $appLog -Tail 4 | ForEach-Object { Write-Host "  $_" }
}

Write-Section 'Verdict'
$stackProblems = @($problems | Where-Object { $_ -ne 'maxsunsync2-files' })
if ($stackProblems.Count -eq 0) {
    Write-Ok 'The STC device, STC driver, I2C0 driver and \\.\STC0001 device path all look present. The custom controller (bin\stc-led.exe) can talk to the MCU.'
    if ($problems -contains 'maxsunsync2-files') {
        Write-Warn 'MaxsunSync2 itself is not installed (Program Files folder missing). This does NOT block bin\stc-led.exe; reinstall MaxsunSync2 only if you want its GUI.'
    } else {
        Write-Ok 'MaxsunSync2 executable is present too. If it still misses the board, restart MaxsunSyncService or reinstall it, and close other RGB tools.'
    }
    Write-Host 'No BIOS change is required for the driver stack that is now working.'
    exit 0
} else {
    Write-Bad ("Blocking/missing items: {0}" -f ($stackProblems -join ', '))
    Write-Host ''
    Write-Host 'Recommended order:' -ForegroundColor Cyan
    Write-Host '  1. Make sure the official Intel Serial IO ADL driver is bound to I2C0:'
    Write-Host '     run tools\Install-ADL-Pnp.ps1 from an elevated PowerShell (pnputil installs iaLPSS2_I2C_ADL and iaLPSS2_GPIO2_ADL).'
    Write-Host '  2. Re-run this script. You want ACPI\STC0001 present, StcMcuI2cDriver running, and \\.\STC0001 openable.'
    Write-Host '  3. If ACPI\STC0001 still does not appear AFTER I2C0 is bound, then (and only then) inspect BIOS Advanced -> LED Configuration -> External Control.'
    Write-Host '  4. Reinstall MaxsunSync2 if its Program Files folder is missing (optional for the custom stc-led.exe).'
    exit 1
}
