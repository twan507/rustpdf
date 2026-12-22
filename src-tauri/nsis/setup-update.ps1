# Sets up or removes machine-wide RustPDF update folders and Windows scheduled tasks.
# Compatible with Windows PowerShell 5.1 (64-bit and 32-bit); ASCII only.
#
# Usage:
#   setup-update.ps1 -Action Install|Remove|EmitXml -InstallDir <dir>
#                    [-Root <default %ProgramData%\RustPDF>]
#                    [-TaskPrefix <default "RustPDF ">]
#                    [-KeepExisting] [-OutDir <for EmitXml>]
#
# Exit codes: 0 = success, 1 = error (prints reason).

param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('Install', 'Remove', 'EmitXml')]
    [string]$Action,

    [string]$InstallDir = '',

    [string]$Root = '',

    [string]$TaskPrefix = 'RustPDF ',

    [switch]$KeepExisting,

    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'

function Trim-TrailingSep {
    param([string]$Path)
    if ([string]::IsNullOrEmpty($Path)) { return '' }
    $trimmed = $Path.Trim()
    while ($trimmed.Length -gt 1 -and ($trimmed.EndsWith('\') -or $trimmed.EndsWith('/'))) {
        if ($trimmed.Length -ge 2 -and $trimmed[$trimmed.Length - 2] -eq ':') {
            break
        }
        $trimmed = $trimmed.Substring(0, $trimmed.Length - 1)
    }
    return $trimmed
}

function Escape-XmlText {
    param([string]$Text)
    return $Text.Replace('&', '&amp;').Replace('<', '&lt;').Replace('>', '&gt;')
}

function Get-RawAttributes {
    param([string]$Path)
    try {
        return [IO.File]::GetAttributes($Path)
    } catch {
        return $null
    }
}

function Remove-IfLinkOrFile {
    param([string]$Path)
    $attrs = Get-RawAttributes -Path $Path
    if ($null -eq $attrs) { return }
    $isReparse = (($attrs -band [IO.FileAttributes]::ReparsePoint) -ne 0)
    $isDir = (($attrs -band [IO.FileAttributes]::Directory) -ne 0)
    if ($isReparse) {
        if (($attrs -band [IO.FileAttributes]::ReadOnly) -ne 0) {
            [IO.File]::SetAttributes($Path, ($attrs -band (-bnot [IO.FileAttributes]::ReadOnly)))
        }
        if ($isDir) {
            [IO.Directory]::Delete($Path, $false)
        } else {
            [IO.File]::Delete($Path)
        }
        return
    }
    if (-not $isDir) {
        if (($attrs -band [IO.FileAttributes]::ReadOnly) -ne 0) {
            [IO.File]::SetAttributes($Path, ($attrs -band (-bnot [IO.FileAttributes]::ReadOnly)))
        }
        [IO.File]::Delete($Path)
    }
}

function Remove-TreeSafe {
    param([string]$Path)
    $attrs = Get-RawAttributes -Path $Path
    if ($null -eq $attrs) { return }
    $isReparse = (($attrs -band [IO.FileAttributes]::ReparsePoint) -ne 0)
    $isDir = (($attrs -band [IO.FileAttributes]::Directory) -ne 0)
    if ($isReparse) {
        if (($attrs -band [IO.FileAttributes]::ReadOnly) -ne 0) {
            [IO.File]::SetAttributes($Path, ($attrs -band (-bnot [IO.FileAttributes]::ReadOnly)))
        }
        if ($isDir) {
            [IO.Directory]::Delete($Path, $false)
        } else {
            [IO.File]::Delete($Path)
        }
        return
    }
    if (-not $isDir) {
        if (($attrs -band [IO.FileAttributes]::ReadOnly) -ne 0) {
            [IO.File]::SetAttributes($Path, ($attrs -band (-bnot [IO.FileAttributes]::ReadOnly)))
        }
        [IO.File]::Delete($Path)
        return
    }
    foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($Path)) {
        Remove-TreeSafe -Path $entry
    }
    if (($attrs -band [IO.FileAttributes]::ReadOnly) -ne 0) {
        [IO.File]::SetAttributes($Path, ($attrs -band (-bnot [IO.FileAttributes]::ReadOnly)))
    }
    [IO.Directory]::Delete($Path, $false)
}

function Invoke-Native {
    param(
        [string]$Exe,
        [string[]]$Arguments
    )
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $output = & $Exe @Arguments 2>&1
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prev
    }
    return @{
        ExitCode = $code
        Output = ($output | ForEach-Object { $_.ToString() }) -join '; '
    }
}

function Invoke-Icacls {
    param([string[]]$Arguments)
    $icacls = Join-Path $env:SystemRoot 'System32\icacls.exe'
    $res = Invoke-Native -Exe $icacls -Arguments $Arguments
    if ($res.ExitCode -ne 0) {
        throw "icacls failed (exit $($res.ExitCode)): $($res.Output)"
    }
}

function Test-TaskExists {
    param([string]$TaskName)
    $schtasks = Join-Path $env:SystemRoot 'System32\schtasks.exe'
    $res = Invoke-Native -Exe $schtasks -Arguments @('/query', '/tn', $TaskName)
    return ($res.ExitCode -eq 0)
}

function Build-ServiceTaskXml {
    param([string]$ExeDir)
    $cmdText = Escape-XmlText -Text ('"' + (Join-Path $ExeDir 'rustpdf.exe') + '"')
    return @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Checks for new versions of RustPDF and installs them when you ask.</Description>
  </RegistrationInfo>
  <Triggers>
    <BootTrigger>
      <Enabled>true</Enabled>
    </BootTrigger>
    <TimeTrigger>
      <Repetition>
        <Interval>PT6H</Interval>
        <StopAtDurationEnd>false</StopAtDurationEnd>
      </Repetition>
      <StartBoundary>2000-01-01T00:00:00</StartBoundary>
      <Enabled>true</Enabled>
    </TimeTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT1H</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>$cmdText</Command>
      <Arguments>update-service</Arguments>
    </Exec>
  </Actions>
</Task>
"@
}

function Build-ReminderTaskXml {
    param([string]$ExeDir)
    $cmdText = Escape-XmlText -Text ('"' + (Join-Path $ExeDir 'rustpdf.exe') + '"')
    return @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Tells you when a new version of RustPDF is ready.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <Delay>PT3M</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <GroupId>S-1-5-32-545</GroupId>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT12H</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>$cmdText</Command>
      <Arguments>update-prompt</Arguments>
    </Exec>
  </Actions>
</Task>
"@
}

function Register-TaskFromXml {
    param(
        [string]$TaskName,
        [string]$XmlContent,
        [bool]$KeepIfPresent
    )
    if ($KeepIfPresent -and (Test-TaskExists -TaskName $TaskName)) {
        return
    }
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("rustpdf-task-" + [guid]::NewGuid().ToString('N') + '.xml')
    try {
        [IO.File]::WriteAllText($tmp, $XmlContent, [Text.Encoding]::Unicode)
        $schtasks = Join-Path $env:SystemRoot 'System32\schtasks.exe'
        $res = Invoke-Native -Exe $schtasks -Arguments @('/create', '/tn', $TaskName, '/xml', $tmp, '/f')
        if ($res.ExitCode -ne 0) {
            throw "schtasks /create failed for '$TaskName' (exit $($res.ExitCode)): $($res.Output)"
        }
    } finally {
        if (Test-Path -LiteralPath $tmp) {
            [IO.File]::Delete($tmp)
        }
    }
}

function Grant-AuthenticatedUsersRun {
    param([string]$TaskName)
    # Task Scheduler DACLs place inherited ACEs before explicit ACEs (non-canonical order),
    # so .NET CommonSecurityDescriptor refuses to edit them. Edit SDDL directly and verify.
    $ace = '(A;;0x1200a9;;;AU)'
    $svc = New-Object -ComObject Schedule.Service
    $svc.Connect()
    $task = $svc.GetFolder('\').GetTask($TaskName)
    $sddl = $task.GetSecurityDescriptor(7) # OWNER | GROUP | DACL, never SACL
    if (-not $sddl.Contains($ace)) {
        if ($sddl -notmatch 'D:') {
            throw "SDDL for '$TaskName' has no DACL: $sddl"
        }
        $daclIdx = $sddl.IndexOf('D:')
        $saclIdx = $sddl.IndexOf('S:', $daclIdx)
        if ($saclIdx -ge 0) {
            $newSddl = $sddl.Substring(0, $saclIdx) + $ace + $sddl.Substring($saclIdx)
        } else {
            $newSddl = $sddl + $ace
        }
        $task.SetSecurityDescriptor($newSddl, 0)
    }
    $verify = $svc.GetFolder('\').GetTask($TaskName).GetSecurityDescriptor(7)
    if (-not $verify.Contains($ace)) {
        throw "ACE $ace missing after SetSecurityDescriptor for '$TaskName': $verify"
    }
}

try {
    if ([string]::IsNullOrWhiteSpace($Root)) {
        $progData = $env:ProgramData
        if ([string]::IsNullOrWhiteSpace($progData)) {
            $progData = 'C:\ProgramData'
        }
        $Root = Join-Path $progData 'RustPDF'
    }
    $Root = Trim-TrailingSep -Path $Root
    $InstallDir = Trim-TrailingSep -Path $InstallDir

    $serviceTask = $TaskPrefix + 'Update'
    $reminderTask = $TaskPrefix + 'Update Reminder'

    if ($Action -eq 'EmitXml') {
        if ([string]::IsNullOrWhiteSpace($InstallDir)) {
            throw "EmitXml requires -InstallDir"
        }
        if ($InstallDir.Contains('"')) {
            throw "InstallDir must not contain quotes"
        }
        if ([string]::IsNullOrWhiteSpace($OutDir)) {
            throw "EmitXml requires -OutDir"
        }
        [IO.Directory]::CreateDirectory($OutDir) | Out-Null
        $svcXml = Build-ServiceTaskXml -ExeDir $InstallDir
        $remXml = Build-ReminderTaskXml -ExeDir $InstallDir
        [IO.File]::WriteAllText((Join-Path $OutDir 'update.xml'), $svcXml, [Text.Encoding]::Unicode)
        [IO.File]::WriteAllText((Join-Path $OutDir 'update-reminder.xml'), $remXml, [Text.Encoding]::Unicode)
        exit 0
    }

    if ($Action -eq 'Remove') {
        $schtasks = Join-Path $env:SystemRoot 'System32\schtasks.exe'
        foreach ($taskName in @($serviceTask, $reminderTask)) {
            if (Test-TaskExists -TaskName $taskName) {
                $res = Invoke-Native -Exe $schtasks -Arguments @('/delete', '/tn', $taskName, '/f')
                if ($res.ExitCode -ne 0) {
                    throw "schtasks /delete failed for '$taskName' (exit $($res.ExitCode)): $($res.Output)"
                }
            }
        }
        Remove-TreeSafe -Path $Root
        exit 0
    }

    if ($Action -eq 'Install') {
        if ([string]::IsNullOrWhiteSpace($InstallDir)) {
            throw "Install requires -InstallDir"
        }
        if ($InstallDir.Contains('"')) {
            throw "InstallDir must not contain quotes"
        }

        $updates = Join-Path $Root 'updates'
        $requests = Join-Path $Root 'requests'

        # 1. Remove any junction/symlink (or stray file) at Root without touching targets,
        #    then immediately lock Root before inspecting or creating subdirectories.
        Remove-IfLinkOrFile -Path $Root
        [IO.Directory]::CreateDirectory($Root) | Out-Null
        Invoke-Icacls @($Root, '/setowner', '*S-1-5-32-544', '/L', '/Q')
        Invoke-Icacls @($Root, '/inheritance:r', '/grant:r', '*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F', '*S-1-5-32-545:(OI)(CI)RX', '/L', '/Q')

        Remove-IfLinkOrFile -Path $updates
        Remove-IfLinkOrFile -Path $requests
        foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($Root)) {
            $ea = Get-RawAttributes -Path $entry
            if ($null -ne $ea -and (($ea -band [IO.FileAttributes]::ReparsePoint) -ne 0)) {
                Remove-IfLinkOrFile -Path $entry
            }
        }

        # 2. Create updates and requests, strip any direct reparse points inside them,
        #    then enforce Administrators ownership and clean ACLs across the entire tree.
        [IO.Directory]::CreateDirectory($updates) | Out-Null
        [IO.Directory]::CreateDirectory($requests) | Out-Null
        foreach ($sub in @($updates, $requests)) {
            foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($sub)) {
                $ea = Get-RawAttributes -Path $entry
                if ($null -ne $ea -and (($ea -band [IO.FileAttributes]::ReparsePoint) -ne 0)) {
                    Remove-IfLinkOrFile -Path $entry
                }
            }
        }

        Invoke-Icacls @($Root, '/setowner', '*S-1-5-32-544', '/T', '/C', '/L', '/Q')
        Invoke-Icacls @($Root, '/reset', '/T', '/C', '/L', '/Q')
        Invoke-Icacls @($Root, '/inheritance:r', '/grant:r', '*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F', '*S-1-5-32-545:(OI)(CI)RX', '/L', '/Q')

        # 3. Allow Users on requests itself to create/delete marker files, not subdirectories.
        Invoke-Icacls @($requests, '/grant', '*S-1-5-32-545:(RX,WD,DC)', '/L', '/Q')

        # 4. Clean pre-existing files in updates and requests (except plain file requests\auto-off).
        if (-not $KeepExisting) {
            foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($updates)) {
                Remove-TreeSafe -Path $entry
            }
            foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($requests)) {
                $name = [IO.Path]::GetFileName($entry)
                $ea = Get-RawAttributes -Path $entry
                $isPlainAutoOff = ($name -ieq 'auto-off') -and ($null -ne $ea) `
                    -and (($ea -band [IO.FileAttributes]::Directory) -eq 0) `
                    -and (($ea -band [IO.FileAttributes]::ReparsePoint) -eq 0)
                if (-not $isPlainAutoOff) {
                    Remove-TreeSafe -Path $entry
                }
            }
        }

        # 5. Register both scheduled tasks (leave existing intact when -KeepExisting).
        $svcXml = Build-ServiceTaskXml -ExeDir $InstallDir
        $remXml = Build-ReminderTaskXml -ExeDir $InstallDir
        Register-TaskFromXml -TaskName $serviceTask -XmlContent $svcXml -KeepIfPresent:$KeepExisting.IsPresent
        Register-TaskFromXml -TaskName $reminderTask -XmlContent $remXml -KeepIfPresent:$KeepExisting.IsPresent

        # 6. Ensure Authenticated Users have Read + Execute (0x1200a9) on the Update task.
        Grant-AuthenticatedUsersRun -TaskName $serviceTask
        exit 0
    }

    throw "Unsupported action: $Action"
} catch {
    Write-Output ("setup-update failed: " + $_.Exception.Message)
    exit 1
}
