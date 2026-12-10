param(
    [switch]$OpenSettings
)

$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$ExePath = Join-Path $Root "target\release\rustpdf.exe"
if (-not (Test-Path $ExePath)) {
    $ExePath = Join-Path $Root "target\debug\rustpdf.exe"
}
if (-not (Test-Path $ExePath)) {
    throw "rustpdf.exe not found in target/release or target/debug"
}

$DocIcon = Join-Path $Root "resources\icons\rustpdf-doc.ico"
$IconSpec = if (Test-Path $DocIcon) { "`"$DocIcon`",0" } else { "`"$ExePath`",0" }
$ProgId = "RustPDF.Document"

# 1. ProgID registration
New-Item -Path "HKCU:\Software\Classes\$ProgId" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId" -Name "(Default)" -Value "PDF Document (RustPDF)"
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId" -Name "FriendlyTypeName" -Value "PDF Document (RustPDF)"

New-Item -Path "HKCU:\Software\Classes\$ProgId\DefaultIcon" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId\DefaultIcon" -Name "(Default)" -Value $IconSpec

New-Item -Path "HKCU:\Software\Classes\$ProgId\shell" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId\shell" -Name "(Default)" -Value "open"

New-Item -Path "HKCU:\Software\Classes\$ProgId\shell\open" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId\shell\open" -Name "(Default)" -Value "Open with RustPDF"
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId\shell\open" -Name "FriendlyAppName" -Value "RustPDF"

New-Item -Path "HKCU:\Software\Classes\$ProgId\shell\open\command" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\$ProgId\shell\open\command" -Name "(Default)" -Value "`"$ExePath`" `"%1`""

# 2. Applications\rustpdf.exe registration
$AppKey = "HKCU:\Software\Classes\Applications\rustpdf.exe"
New-Item -Path $AppKey -Force | Out-Null
Set-ItemProperty -Path $AppKey -Name "FriendlyAppName" -Value "RustPDF"
New-Item -Path "$AppKey\DefaultIcon" -Force | Out-Null
Set-ItemProperty -Path "$AppKey\DefaultIcon" -Name "(Default)" -Value $IconSpec
New-Item -Path "$AppKey\SupportedTypes" -Force | Out-Null
Set-ItemProperty -Path "$AppKey\SupportedTypes" -Name ".pdf" -Value ""
New-Item -Path "$AppKey\shell\open\command" -Force | Out-Null
Set-ItemProperty -Path "$AppKey\shell\open\command" -Name "(Default)" -Value "`"$ExePath`" `"%1`""

# 3. .pdf extension & OpenWithProgids
New-Item -Path "HKCU:\Software\Classes\.pdf" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\.pdf" -Name "(Default)" -Value $ProgId
Set-ItemProperty -Path "HKCU:\Software\Classes\.pdf" -Name "Content Type" -Value "application/pdf"
Set-ItemProperty -Path "HKCU:\Software\Classes\.pdf" -Name "PerceivedType" -Value "document"

New-Item -Path "HKCU:\Software\Classes\.pdf\OpenWithProgids" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\Classes\.pdf\OpenWithProgids" -Name $ProgId -Value ""

# 4. Windows 10/11 Default Programs Capabilities & RegisteredApplications
$CapKey = "HKCU:\Software\RustPDF\Capabilities"
New-Item -Path "$CapKey\FileAssociations" -Force | Out-Null
Set-ItemProperty -Path $CapKey -Name "ApplicationName" -Value "RustPDF"
Set-ItemProperty -Path $CapKey -Name "ApplicationDescription" -Value "RustPDF — Native PDF Viewer, Editor & CAD Markup Suite"
Set-ItemProperty -Path $CapKey -Name "ApplicationIcon" -Value "`"$ExePath`",0"
Set-ItemProperty -Path "$CapKey\FileAssociations" -Name ".pdf" -Value $ProgId

New-Item -Path "HKCU:\Software\RegisteredApplications" -Force | Out-Null
Set-ItemProperty -Path "HKCU:\Software\RegisteredApplications" -Name "RustPDF" -Value "Software\RustPDF\Capabilities"

# 5. Notify Explorer
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class ShellNotify {
    [DllImport("shell32.dll")]
    public static extern void SHChangeNotify(int wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);
}
"@
[ShellNotify]::SHChangeNotify(0x08000000, 0x1000, [IntPtr]::Zero, [IntPtr]::Zero)
Write-Host "Registered HKCU Default PDF App association for RustPDF (ProgId=$ProgId, Icon=$IconSpec)"

$UserChoiceKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf\UserChoice"
$CurProgId = $null
if (Test-Path $UserChoiceKey) {
    $CurProgId = (Get-ItemProperty -Path $UserChoiceKey -Name "ProgId" -ErrorAction SilentlyContinue).ProgId
}
if ($OpenSettings -and $CurProgId -and ($CurProgId -ne $ProgId)) {
    Write-Host "Current .pdf UserChoice is '$CurProgId' — opening Windows Default Apps for RustPDF..."
    Start-Process "ms-settings:defaultapps?registeredAppUser=RustPDF"
}
