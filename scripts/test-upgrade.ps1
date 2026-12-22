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

$oldVersion = Get-SetupVersion $OldSetup
$newVersion = Get-SetupVersion $NewSetup
Write-Host "Upgrade $oldVersion -> $newVersion"

Assert-True ((Install-Setup $OldSetup @('/S')) -eq 0) "published $oldVersion installs"
Assert-True ((Get-Item $exe).VersionInfo.ProductVersion -like "$oldVersion*") "installed version is $oldVersion"

# Same flags as INSTALLER_ARGS in updater.rs, which RustPDF 1.0.0 starts with administrator rights
Assert-True ((Install-Setup $NewSetup @('/P', '/R', '/UPDATE')) -eq 0) "$newVersion installs over it"
$printed = (& $exe --version | Out-String).Trim()
Assert-True ($printed -eq "rustpdf $newVersion") "installed version is $newVersion ($printed)"
Assert-True (Wait-Until { Get-App } 30) 'RustPDF opens again after the upgrade'
foreach ($t in $tasks) { Assert-True (Test-Task $t) "task $t exists" }

schtasks.exe /run /tn $tasks[0] | Out-Null
$stateFile = Join-Path $data 'update.json'
$checked = Wait-Until { (Test-Path $stateFile) -and (Get-Content $stateFile -Raw | ConvertFrom-Json).last_check } 90
Assert-True $checked 'the update task runs and writes its state'

Get-App | Stop-Process -Force
Start-Process (Join-Path $dir 'uninstall.exe') -ArgumentList '/S'
Assert-True (Wait-Until { -not (Test-Path $exe) -and -not (Test-Path $data) } 90) 'uninstall removes the app and its update folder'
foreach ($t in $tasks) { Assert-True (Wait-Until { -not (Test-Task $t) } 20) "uninstall removes task $t" }

if ($script:failures -gt 0) { Write-Host "test-upgrade: $($script:failures) failure(s)"; exit 1 }
Write-Host 'test-upgrade: all checks passed'
exit 0
