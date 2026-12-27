# Installs the published RustPDF, upgrades it the way that version does, then checks the result.
# CI only: it installs into Program Files and removes RustPDF at the end. ASCII only.
#
# Usage: test-upgrade.ps1 -OldSetup <published setup.exe> -NewSetup <new setup.exe>

param(
    [Parameter(Mandatory = $true)][string]$OldSetup,
    [Parameter(Mandatory = $true)][string]$NewSetup
)

$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true') { throw 'test-upgrade.ps1 replaces the installed RustPDF, so it runs in CI only.' }

$dir = Join-Path $env:ProgramFiles 'RustPDF'
$exe = Join-Path $dir 'rustpdf.exe'
$data = Join-Path ([Environment]::GetFolderPath('CommonApplicationData')) 'RustPDF'
$tasks = 'RustPDF Update', 'RustPDF Update Reminder'
$script:failures = 0

function Assert-True([bool]$Condition, [string]$Message) {
    if ($Condition) { Write-Host "PASS $Message" } else { Write-Host "FAIL $Message"; $script:failures++ }
}
function Wait-Until([scriptblock]$Check, [int]$Seconds) {
    $end = (Get-Date).AddSeconds($Seconds)
    do { if (& $Check) { return $true }; Start-Sleep -Milliseconds 500 } while ((Get-Date) -lt $end)
    return $false
}
function Install-Setup([string]$Path, [string[]]$Arguments) {
    # Not -Wait: it would also wait for the app that /R opens
    $p = Start-Process $Path -ArgumentList $Arguments -PassThru
    $null = $p.Handle
    if (-not $p.WaitForExit(300000)) { throw "$Path did not finish" }
    return $p.ExitCode
}
function Get-SetupVersion([string]$Path) { return [regex]::Match((Split-Path $Path -Leaf), '_(\d+\.\d+\.\d+)_').Groups[1].Value }
function Get-App { return Get-Process rustpdf -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } }
function Test-Task([string]$Name) { $ErrorActionPreference = 'Continue'; schtasks.exe /query /tn $Name *> $null; return $LASTEXITCODE -eq 0 }

# Since 1.0.3 the task asks the download site before installing, and the site does not offer the build
# under test yet: it would answer "up to date" and drop it. Out of reach, the task installs what it has.
$updateHost = 'rustpdf.twan.io.vn'
$hostsFile = Join-Path ([Environment]::SystemDirectory) 'drivers\etc\hosts'
$hostsBefore = [IO.File]::ReadAllText($hostsFile)
function Set-UpdateSite([bool]$Reachable) {
    $text = $hostsBefore
    if (-not $Reachable) { $text += "`r`n127.0.0.1 $updateHost`r`n::1 $updateHost`r`n" }
    [IO.File]::WriteAllText($hostsFile, $text)
    Clear-DnsClientCache
}

function Get-InstalledVersion { return (& $exe --version | Out-String).Trim() }
function Remove-RustPdf {
    Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith("$dir\") } | Stop-Process -Force
    Start-Process (Join-Path $dir 'uninstall.exe') -ArgumentList '/S'
    Assert-True (Wait-Until { -not (Test-Path $exe) -and -not (Test-Path $data) } 90) 'uninstall removes the app and its update folder'
    foreach ($t in $tasks) { Assert-True (Wait-Until { -not (Test-Task $t) } 20) "uninstall removes task $t" }
}

$oldVersion = Get-SetupVersion $OldSetup
$newVersion = Get-SetupVersion $NewSetup
$stateFile = Join-Path $data 'update.json'

# --- 1. The user starts the installer from the app, as RustPDF 1.0.0 does ---
Write-Host "Upgrade $oldVersion -> $newVersion with the installer window"
Assert-True ((Install-Setup $OldSetup @('/S')) -eq 0) "published $oldVersion installs"
Assert-True ((Get-Item $exe).VersionInfo.ProductVersion -like "$oldVersion*") "installed version is $oldVersion"
$hasService = Test-Task $tasks[0]

# Same flags as INSTALLER_ARGS in updater.rs
Assert-True ((Install-Setup $NewSetup @('/P', '/R', '/UPDATE')) -eq 0) "$newVersion installs over it"
$printed = Get-InstalledVersion
Assert-True ($printed -eq "rustpdf $newVersion") "installed version is $newVersion ($printed)"
Assert-True (Wait-Until { Get-App } 30) 'RustPDF opens again after the upgrade'
foreach ($t in $tasks) { Assert-True (Test-Task $t) "task $t exists" }

schtasks.exe /run /tn $tasks[0] | Out-Null
$checked = Wait-Until { (Test-Path $stateFile) -and (Get-Content $stateFile -Raw | ConvertFrom-Json).last_check } 90
Assert-True $checked 'the update task runs and writes its state'
Remove-RustPdf

# --- 2. The published version installs the new one by itself, through its SYSTEM task ---
if (-not $hasService -or [version]$newVersion -le [version]$oldVersion) {
    Write-Host "SKIP silent update: needs a published version with the update task and a newer build"
} else {
    Write-Host "Silent update $oldVersion -> $newVersion while RustPDF is open"
    Assert-True ((Install-Setup $OldSetup @('/S')) -eq 0) "published $oldVersion installs again"
    Set-UpdateSite $false
    $away = -not ([Net.Dns]::GetHostAddresses($updateHost) | Where-Object { -not [Net.IPAddress]::IsLoopback($_) })
    Assert-True $away 'the download site is out of reach'
    $app = Start-Process $exe -PassThru
    Start-Sleep -Seconds 8
    Assert-True (-not $app.HasExited) "RustPDF $oldVersion is open"

    # What the task leaves behind once it has downloaded a release
    $file = "RustPDF_${newVersion}_x64-setup.exe"
    Copy-Item $NewSetup (Join-Path $data "updates\$file")
    $record = @{ version = $newVersion; file = $file; sha256 = (Get-FileHash $NewSetup -Algorithm SHA256).Hash.ToLower(); size = (Get-Item $NewSetup).Length }
    [IO.File]::WriteAllText((Join-Path $data 'updates\ready.json'), ($record | ConvertTo-Json -Compress))
    [IO.File]::WriteAllText((Join-Path $data 'requests\install'), '')
    schtasks.exe /run /tn $tasks[0] | Out-Null

    $done = Wait-Until { (Test-Path $stateFile) -and (Get-Content $stateFile -Raw | ConvertFrom-Json).installed.version -eq $newVersion } 180
    Assert-True ($done -and (Get-Content $stateFile -Raw | ConvertFrom-Json).installed.ok) "the task installs $newVersion"
    $printed = Get-InstalledVersion
    Assert-True ($printed -eq "rustpdf $newVersion") "installed version is $newVersion ($printed)"
    Assert-True (Wait-Until { $app.HasExited -and (Get-App) } 60) 'the open window switches to the new version'
    foreach ($t in $tasks) { Assert-True (Test-Task $t) "task $t exists" }
    Get-Content (Join-Path $data 'update.log') | ForEach-Object { Write-Host "  log $_" }
    Set-UpdateSite $true
    Remove-RustPdf
}

if ($script:failures -gt 0) { Write-Host "test-upgrade: $($script:failures) failure(s)"; exit 1 }
Write-Host 'test-upgrade: all checks passed'
exit 0
