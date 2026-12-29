$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root
try {
    # 1. Locate Visual Studio 2022 MSVC x64 environment (vcvars64.bat)
    $FallbackVcVars = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
    $VcVars = $null

    $VsWhereCandidates = @(
        (Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"),
        (Join-Path $env:ProgramFiles "Microsoft Visual Studio\Installer\vswhere.exe")
    )
    $VsWhereCmd = Get-Command vswhere.exe -ErrorAction SilentlyContinue
    if ($VsWhereCmd) {
        $VsWhereCandidates += $VsWhereCmd.Source
    }
    $VsWhere = $VsWhereCandidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1

    if ($VsWhere) {
        $InstallPath = & $VsWhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $FirstPath = ($InstallPath | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | Select-Object -First 1)
        if ($FirstPath) {
            $Candidate = Join-Path $FirstPath.Trim() "VC\Auxiliary\Build\vcvars64.bat"
            if (Test-Path $Candidate) {
                $VcVars = $Candidate
            }
        }
    }

    if (-not $VcVars -and (Test-Path $FallbackVcVars)) {
        $VcVars = $FallbackVcVars
    }

    if (-not $VcVars) {
        Write-Error "Could not locate vcvars64.bat. Install Visual Studio 2022 Build Tools with 'Desktop development with C++'."
        exit 1
    }

    Write-Host "Loading MSVC x64 environment from: $VcVars"
    $EnvLines = cmd.exe /d /s /c "call `"$VcVars`" >nul && set"
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    foreach ($Line in $EnvLines) {
        $Sep = $Line.IndexOf('=')
        if ($Sep -gt 0) {
            $Key = $Line.Substring(0, $Sep)
            $Val = $Line.Substring($Sep + 1)
            [System.Environment]::SetEnvironmentVariable($Key, $Val, "Process")
        }
    }

    # 2. Download PDFium runtime DLL & bundled OCR runtime if missing
    Write-Host "Ensuring PDFium runtime binary is present..."
    $global:LASTEXITCODE = 0
    & (Join-Path $PSScriptRoot "fetch-pdfium.ps1")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "Ensuring bundled Vietnamese/English OCR runtime is present..."
    $global:LASTEXITCODE = 0
    & (Join-Path $PSScriptRoot "fetch-ocr.ps1")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    # 3. Install frontend dependencies if node_modules is missing
    $NodeModulesDir = Join-Path $Root "node_modules"
    if (-not (Test-Path $NodeModulesDir)) {
        Write-Host "Installing frontend dependencies (pnpm install --frozen-lockfile)..."
        & pnpm install --frozen-lockfile
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } else {
        Write-Host "node_modules already exists; skipping pnpm install."
    }

    # A release without its What's new entry must not be built
    & pnpm run test:notes
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    # 4. Build Windows Explorer COM Shell Preview DLL and copy into resources/bin
    Write-Host "Building rustpdf-shell-preview (release)..."
    & cargo build --release -p rustpdf-shell-preview
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $PreviewSrc = Join-Path $Root "target\release\rustpdf_shell_preview.dll"
    $BinDir = Join-Path $Root "resources\bin"
    New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
    $PreviewDst = Join-Path $BinDir "rustpdf_shell_preview.dll"
    if (-not (Test-Path $PreviewSrc)) {
        Write-Error "Expected preview DLL not found at $PreviewSrc"
        exit 1
    }
    Copy-Item -Force $PreviewSrc $PreviewDst
    Write-Host "Copied shell preview DLL -> $PreviewDst"

    # 5. Build production Tauri desktop app & NSIS installer. The update address is embedded in the
    #    app; a build without it never checks for updates.
    if (-not $env:RUSTPDF_UPDATE_URL) { $env:RUSTPDF_UPDATE_URL = "https://rustpdf.twan.io.vn/" }
    Write-Host "Update address: $env:RUSTPDF_UPDATE_URL"
    Write-Host "Building RustPDF release bundle (pnpm tauri build)..."
    & pnpm tauri build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $NsisDir = Join-Path $Root "target\release\bundle\nsis"
    if (Test-Path $NsisDir) {
        Get-ChildItem -Path $NsisDir -Filter "*.exe" | ForEach-Object {
            Write-Host ("Release installer ready: {0} ({1:N2} MB)" -f $_.FullName, ($_.Length / 1MB))
        }
    }

    # 6. Drop build output that this and recent builds no longer use
    & node (Join-Path $PSScriptRoot "target-sweep.cjs")
    $global:LASTEXITCODE = 0
} finally {
    Pop-Location
}
