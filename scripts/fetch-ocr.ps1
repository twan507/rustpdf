$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $Root "resources\bin"
$TessDir = Join-Path $Root "resources\tessdata"
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
New-Item -ItemType Directory -Force -Path $TessDir | Out-Null

$TessDll = Join-Path $BinDir "tesseract55.dll"
$LeptDll = Join-Path $BinDir "leptonica-1.87.0.dll"
$VieData = Join-Path $TessDir "vie.traineddata"
$EngData = Join-Path $TessDir "eng.traineddata"

if ((Test-Path $TessDll) -and (Test-Path $LeptDll) -and (Test-Path $VieData) -and (Test-Path $EngData)) {
    Write-Host "Bundled Tesseract OCR runtime and Vietnamese/English models already present."
    exit 0
}

if (-not ((Test-Path $TessDll) -and (Test-Path $LeptDll))) {
    $PkgVer = "5.5.6"
    $PkgUrl = "https://api.nuget.org/v3-flatcontainer/tesseractocr/$PkgVer/tesseractocr.$PkgVer.nupkg"
    $TmpZip = Join-Path $BinDir "_tesseract_nuget.zip"
    Write-Host "Downloading TesseractOCR $PkgVer native win-x64 DLLs..."
    Invoke-WebRequest -Uri $PkgUrl -OutFile $TmpZip -UseBasicParsing

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $Zip = [System.IO.Compression.ZipFile]::OpenRead($TmpZip)
    try {
        foreach ($Rel in @("runtimes/win-x64/native/tesseract55.dll", "runtimes/win-x64/native/leptonica-1.87.0.dll")) {
            $Entry = $Zip.GetEntry($Rel)
            if (-not $Entry) {
                throw "Expected entry $Rel not found inside TesseractOCR package"
            }
            $Dst = Join-Path $BinDir (Split-Path $Rel -Leaf)
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($Entry, $Dst, $true)
        }
    } finally {
        $Zip.Dispose()
    }
    Remove-Item -Force $TmpZip
}

if (-not (Test-Path $VieData)) {
    $VieUrl = "https://github.com/tesseract-ocr/tessdata_fast/raw/main/vie.traineddata"
    Write-Host "Downloading Vietnamese OCR model (tessdata_fast/vie.traineddata)..."
    Invoke-WebRequest -Uri $VieUrl -OutFile $VieData -UseBasicParsing
}

if (-not (Test-Path $EngData)) {
    $EngUrl = "https://github.com/tesseract-ocr/tessdata_fast/raw/main/eng.traineddata"
    Write-Host "Downloading English OCR model (tessdata_fast/eng.traineddata)..."
    Invoke-WebRequest -Uri $EngUrl -OutFile $EngData -UseBasicParsing
}

$TotalMb = (((Get-Item $TessDll).Length + (Get-Item $LeptDll).Length + (Get-Item $VieData).Length + (Get-Item $EngData).Length) / 1MB)
Write-Host ("Bundled OCR runtime ready ({0:N2} MB uncompressed)" -f $TotalMb)
