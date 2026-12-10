$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $Root "resources\bin"
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

$TgzPath = Join-Path $BinDir "pdfium-win-x64.tgz"
$DllPath = Join-Path $BinDir "pdfium.dll"
$LicensePath = Join-Path $BinDir "PDFIUM_LICENSE"

if (Test-Path $DllPath) {
    Write-Host "pdfium.dll already exists at $DllPath"
    exit 0
}

$Url = "https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-win-x64.tgz"
Write-Host "Downloading $Url ..."
Invoke-WebRequest -Uri $Url -OutFile $TgzPath -UseBasicParsing

$TempExtract = Join-Path $BinDir "_extract_tmp"
if (Test-Path $TempExtract) { Remove-Item -Recurse -Force $TempExtract }
New-Item -ItemType Directory -Force -Path $TempExtract | Out-Null

Write-Host "Extracting pdfium-win-x64.tgz ..."
& tar -xzf $TgzPath -C $TempExtract
if ($LASTEXITCODE -ne 0) {
    throw "tar extraction failed with exit code $LASTEXITCODE"
}

$ExtractedDll = Join-Path $TempExtract "bin\pdfium.dll"
if (-not (Test-Path $ExtractedDll)) {
    throw "bin/pdfium.dll not found inside archive"
}
Copy-Item -Force $ExtractedDll $DllPath

$ExtractedLicense = Join-Path $TempExtract "LICENSE"
if (Test-Path $ExtractedLicense) {
    Copy-Item -Force $ExtractedLicense $LicensePath
}

Remove-Item -Recurse -Force $TempExtract
Remove-Item -Force $TgzPath

$Info = Get-Item $DllPath
Write-Host ("Ready: {0} ({1:N2} MB)" -f $Info.FullName, ($Info.Length / 1MB))
