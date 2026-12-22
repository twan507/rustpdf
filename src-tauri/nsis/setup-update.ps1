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

function Remove-PathWithRd {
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
    if ($Path.Contains('"')) {
        throw "Path must not contain quotes: $Path"
    }
    # Use cmd /d /c rd /s /q rather than Remove-Item -Recurse so nested junctions are unlinked
    # without traversing into or deleting their targets.
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = (Join-Path $env:SystemRoot 'System32\cmd.exe')
    $psi.Arguments = "/d /c rd /s /q `"$Path`""
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $proc = [Diagnostics.Process]::Start($psi)
    $proc.WaitForExit()
    if ($null -ne (Get-RawAttributes -Path $Path)) {
        throw "rd /s /q failed to remove '$Path' (exit $($proc.ExitCode))"
    }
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

function Test-PathAclTrusted {
    param(
        [string]$Path,
        [bool]$AllowUsersRequestMarkers = $false
    )
    $attrs = Get-RawAttributes -Path $Path
    if ($null -eq $attrs) { return $false }
    if (($attrs -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return $false }
    try {
        $acl = Get-Acl -LiteralPath $Path
    } catch {
        return $false
    }
    $ownerSid = $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value
    if ($ownerSid -ne 'S-1-5-18' -and $ownerSid -ne 'S-1-5-32-544') {
        return $false
    }
    # Write/delete/ACL/ownership bits:
    # WD(0x2) | AD(0x4) | WEA(0x10) | DC(0x40) | WA(0x100) | DE(0x10000) |
    # WDAC(0x40000) | WO(0x80000) | GenericAll(0x10000000) | GenericWrite(0x40000000)
    $writeMask = [int64]0x500D0156
    $reqUsersAllowedWrite = [int64]0x00000042  # WD (CreateFiles) | DC (DeleteChild)
    foreach ($rule in $acl.Access) {
        if ($rule.AccessControlType -ne [Security.AccessControl.AccessControlType]::Allow) {
            continue
        }
        $sid = $rule.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value
        if ($sid -eq 'S-1-5-18' -or $sid -eq 'S-1-5-32-544') {
            continue
        }
        $rights = ([int64]([int]$rule.FileSystemRights)) -band [int64]0xFFFFFFFF
        if ($AllowUsersRequestMarkers -and $sid -eq 'S-1-5-32-545') {
            if ($rule.InheritanceFlags -eq [Security.AccessControl.InheritanceFlags]::None) {
                $forbidden = $writeMask -band (-bnot $reqUsersAllowedWrite)
                if (($rights -band $forbidden) -ne 0) { return $false }
            } else {
                if (($rights -band $writeMask) -ne 0) { return $false }
            }
        } else {
            if (($rights -band $writeMask) -ne 0) { return $false }
        }
    }
    return $true
}

function Test-PreExistingTreeTrusted {
    param(
        [string]$RootPath,
        [string]$UpdatesPath,
        [string]$RequestsPath
    )
    $rootAttrs = Get-RawAttributes -Path $RootPath
    if ($null -eq $rootAttrs) { return $false }
    if (($rootAttrs -band [IO.FileAttributes]::Directory) -eq 0) { return $false }
    if (($rootAttrs -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return $false }

    if (-not (Test-PathAclTrusted -Path $RootPath -AllowUsersRequestMarkers:$false)) {
        return $false
    }

    try {
        foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($RootPath)) {
            $name = [IO.Path]::GetFileName($entry)
            $ea = Get-RawAttributes -Path $entry
            if ($null -eq $ea -or (($ea -band [IO.FileAttributes]::ReparsePoint) -ne 0)) {
                return $false
            }
            if (($ea -band [IO.FileAttributes]::Directory) -ne 0) {
                if ($name -ine 'updates' -and $name -ine 'requests') {
                    return $false
                }
            } else {
                if (-not (Test-PathAclTrusted -Path $entry -AllowUsersRequestMarkers:$false)) {
                    return $false
                }
            }
        }
    } catch {
        return $false
    }

    if ($null -ne (Get-RawAttributes -Path $UpdatesPath)) {
        $ua = Get-RawAttributes -Path $UpdatesPath
        if (($ua -band [IO.FileAttributes]::Directory) -eq 0) { return $false }
        if (-not (Test-PathAclTrusted -Path $UpdatesPath -AllowUsersRequestMarkers:$false)) {
            return $false
        }
        try {
            foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($UpdatesPath)) {
                $ea = Get-RawAttributes -Path $entry
                if ($null -eq $ea -or (($ea -band [IO.FileAttributes]::ReparsePoint) -ne 0)) {
                    return $false
                }
                if (($ea -band [IO.FileAttributes]::Directory) -ne 0) {
                    return $false
                }
                if (-not (Test-PathAclTrusted -Path $entry -AllowUsersRequestMarkers:$false)) {
                    return $false
                }
            }
        } catch {
            return $false
        }
    }

    if ($null -ne (Get-RawAttributes -Path $RequestsPath)) {
        $ra = Get-RawAttributes -Path $RequestsPath
        if (($ra -band [IO.FileAttributes]::Directory) -eq 0) { return $false }
        if (-not (Test-PathAclTrusted -Path $RequestsPath -AllowUsersRequestMarkers:$true)) {
            return $false
        }
    }

    return $true
}

function Remove-OrRelockEntry {
    param([string]$Path)
    try {
        Remove-PathWithRd -Path $Path
    } catch {
        # Locked files (e.g. the currently executing installer) stay on disk; ensure their owner
        # and ACL are reset to Administrators / inherited from the locked parent directory.
        $icacls = Join-Path $env:SystemRoot 'System32\icacls.exe'
        [void](Invoke-Native -Exe $icacls -Arguments @($Path, '/setowner', '*S-1-5-32-544', '/L', '/Q'))
        [void](Invoke-Native -Exe $icacls -Arguments @($Path, '/reset', '/L', '/Q'))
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
        Remove-PathWithRd -Path $Root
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

        # Check before altering ACLs whether an existing tree was already trusted.
        $wasTrustedBefore = Test-PreExistingTreeTrusted -RootPath $Root -UpdatesPath $updates -RequestsPath $requests

        # 1. Remove any junction/symlink (or stray file) at Root without touching targets,
        #    then immediately lock Root before touching subdirectories.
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
        #    and enforce Administrators ownership and clean ACLs across the entire tree.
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

        # 4a. Now that Root is locked, re-apply owner and /reset to both subdirectories so
        #     nothing created during the pre-lock window retains foreign owner/ACEs.
        Invoke-Icacls @($updates, '/setowner', '*S-1-5-32-544', '/T', '/C', '/L', '/Q')
        Invoke-Icacls @($updates, '/reset', '/T', '/C', '/L', '/Q')
        Invoke-Icacls @($requests, '/setowner', '*S-1-5-32-544', '/T', '/C', '/L', '/Q')
        Invoke-Icacls @($requests, '/reset', '/T', '/C', '/L', '/Q')

        # 3. Allow Users on requests itself to create/delete marker files, not subdirectories.
        Invoke-Icacls @($requests, '/grant', '*S-1-5-32-545:(RX,WD,DC)', '/L', '/Q')

        # 4b. Pre-existing content may be kept ONLY when the directory tree was already trusted.
        #     Untrusted trees are purged (including update.json) even when -KeepExisting is set,
        #     preserving only a plain requests\auto-off marker file.
        $purgeRootFiles = (-not $wasTrustedBefore)
        $purgeSubdirs = ((-not $wasTrustedBefore) -or (-not $KeepExisting))

        if ($purgeRootFiles) {
            foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($Root)) {
                $name = [IO.Path]::GetFileName($entry)
                if ($name -ieq 'updates' -or $name -ieq 'requests') {
                    continue
                }
                Remove-OrRelockEntry -Path $entry
            }
        }

        if ($purgeSubdirs) {
            foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($updates)) {
                Remove-OrRelockEntry -Path $entry
            }
            foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($requests)) {
                $name = [IO.Path]::GetFileName($entry)
                $ea = Get-RawAttributes -Path $entry
                $isPlainAutoOff = ($name -ieq 'auto-off') -and ($null -ne $ea) `
                    -and (($ea -band [IO.FileAttributes]::Directory) -eq 0) `
                    -and (($ea -band [IO.FileAttributes]::ReparsePoint) -eq 0)
                if (-not $isPlainAutoOff) {
                    Remove-OrRelockEntry -Path $entry
                }
            }
        }

        # 4c. Read back owner and ACL of all three directories before registering any task.
        if (-not (Test-PathAclTrusted -Path $Root -AllowUsersRequestMarkers:$false)) {
            throw "Final owner/ACL check failed for '$Root'"
        }
        if (-not (Test-PathAclTrusted -Path $updates -AllowUsersRequestMarkers:$false)) {
            throw "Final owner/ACL check failed for '$updates'"
        }
        if (-not (Test-PathAclTrusted -Path $requests -AllowUsersRequestMarkers:$true)) {
            throw "Final owner/ACL check failed for '$requests'"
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
