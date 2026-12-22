# Sets up or removes machine-wide RustPDF update folders and Windows scheduled tasks.
# Compatible with Windows PowerShell 5.1 (64-bit and 32-bit); ASCII only.
#
# Usage:
#   setup-update.ps1 -Action Install|Remove|EmitXml|CheckDir [-InstallDir <dir>]
#                    [-Root <default CommonApplicationData\RustPDF>]
#                    [-TaskPrefix <default "RustPDF ">]
#                    [-KeepExisting] [-OutDir <for EmitXml>]
#
# Exit codes: 0 = success (or inside Program Files for CheckDir), 1 = error (prints reason),
#             3 = outside Program Files (CheckDir).

param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('Install', 'Remove', 'EmitXml', 'CheckDir')]
    [string]$Action,

    [string]$InstallDir = '',

    [string]$Root = '',

    [string]$TaskPrefix = 'RustPDF ',

    [switch]$KeepExisting,

    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'

$script:AdminSid = 'S-1-5-32-544'
$script:TrustedSids = @('S-1-5-18', $script:AdminSid)
$script:UsersSid = 'S-1-5-32-545'
$script:SystemDir = [Environment]::SystemDirectory
$script:ReadExecuteMask = [int64]0x1200A9
$script:RequestMarkerMask = [int64]0x1200EB  # RX | WD (CreateFiles) | DC (DeleteChild), no AD
$script:BaseDirSddl = "O:$($script:AdminSid)G:$($script:AdminSid)D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;$($script:AdminSid))(A;OICI;0x1200a9;;;BU)"
$script:RequestsDirSddl = "$($script:BaseDirSddl)(A;;0x1200eb;;;BU)"
$script:FileSddl = "O:$($script:AdminSid)G:$($script:AdminSid)D:PAI(A;;FA;;;SY)(A;;FA;;;$($script:AdminSid))(A;;0x1200a9;;;BU)"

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
    if ((($attrs -band [IO.FileAttributes]::ReparsePoint) -ne 0) -or (($attrs -band [IO.FileAttributes]::Directory) -eq 0)) {
        Remove-IfLinkOrFile -Path $Path
        return
    }
    if ($Path.Contains('"')) {
        throw "Path must not contain quotes: $Path"
    }
    # Use cmd /d /c rd /s /q rather than Remove-Item -Recurse so nested junctions are unlinked
    # without traversing into or deleting their targets.
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = (Join-Path $script:SystemDir 'cmd.exe')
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

function New-DirSecurity {
    param([string]$Sddl)
    $sec = New-Object Security.AccessControl.DirectorySecurity
    $sec.SetSecurityDescriptorSddlForm(
        $Sddl,
        [Security.AccessControl.AccessControlSections]'Owner, Group, Access'
    )
    return $sec
}

function New-FileSecurity {
    param([string]$Sddl)
    $sec = New-Object Security.AccessControl.FileSecurity
    $sec.SetSecurityDescriptorSddlForm(
        $Sddl,
        [Security.AccessControl.AccessControlSections]'Owner, Group, Access'
    )
    return $sec
}

# Take ownership of a single object (icacls enables SeTakeOwnershipPrivilege even if Administrators is denied).
function Set-ObjectOwner {
    param([string]$Path)
    $icacls = Join-Path $script:SystemDir 'icacls.exe'
    $res = Invoke-Native -Exe $icacls -Arguments @($Path, '/setowner', "*$($script:AdminSid)", '/L', '/Q')
    if ($res.ExitCode -ne 0) {
        throw "icacls /setowner failed on '$Path' (exit $($res.ExitCode)): $($res.Output)"
    }
}

# Create with SDDL from birth, or atomically take ownership + apply protected D:PAI SDDL in one SetAccessControl call.
function Set-StateFolder {
    param(
        [string]$Path,
        [string]$Sddl
    )
    if (-not [IO.Directory]::Exists($Path)) {
        [void][IO.Directory]::CreateDirectory($Path, (New-DirSecurity -Sddl $Sddl))
    } else {
        Set-ObjectOwner -Path $Path
        [IO.Directory]::SetAccessControl($Path, (New-DirSecurity -Sddl $Sddl))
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
        if (($attrs -band [IO.FileAttributes]::Directory) -ne 0) {
            $acl = [IO.Directory]::GetAccessControl($Path)
        } else {
            $acl = [IO.File]::GetAccessControl($Path)
        }
        $sddlForm = $acl.GetSecurityDescriptorSddlForm(
            [Security.AccessControl.AccessControlSections]'Owner, Group, Access'
        )
        $raw = New-Object Security.AccessControl.RawSecurityDescriptor $sddlForm
    } catch {
        return $false
    }
    if ($null -eq $raw.Owner -or ($script:TrustedSids -notcontains $raw.Owner.Value)) {
        return $false
    }
    if ($null -eq $raw.DiscretionaryAcl) {
        return $false
    }
    foreach ($ace in $raw.DiscretionaryAcl) {
        if ($ace.AceQualifier -ne [Security.AccessControl.AceQualifier]::AccessAllowed) {
            continue
        }
        $sid = $ace.SecurityIdentifier.Value
        if ($script:TrustedSids -contains $sid) {
            continue
        }
        if ($sid -ne $script:UsersSid) {
            return $false
        }
        $mask = ([int64]([int]$ace.AccessMask)) -band [int64]0xFFFFFFFF
        $inherits = (([int]$ace.AceFlags -band 3) -ne 0)
        if ($AllowUsersRequestMarkers -and (-not $inherits)) {
            if (($mask -band (-bnot $script:RequestMarkerMask)) -ne 0) { return $false }
        } else {
            if (($mask -band (-bnot $script:ReadExecuteMask)) -ne 0) { return $false }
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
        # Locked files (e.g. the currently executing installer) stay on disk; lock their owner
        # and ACL atomically with D:PAI so no unprivileged account can retain write access.
        $ea = Get-RawAttributes -Path $Path
        if ($null -ne $ea -and (($ea -band [IO.FileAttributes]::ReparsePoint) -eq 0) -and (($ea -band [IO.FileAttributes]::Directory) -eq 0)) {
            Set-ObjectOwner -Path $Path
            [IO.File]::SetAccessControl($Path, (New-FileSecurity -Sddl $script:FileSddl))
        }
    }
}

function Clear-SubdirContents {
    param(
        [string]$UpdatesPath,
        [string]$RequestsPath
    )
    foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($UpdatesPath)) {
        Remove-OrRelockEntry -Path $entry
    }
    foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($RequestsPath)) {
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

function Remove-UpdateTasksAndRoot {
    param(
        [string[]]$TaskNames,
        [string]$RootPath
    )
    $schtasks = Join-Path $script:SystemDir 'schtasks.exe'
    foreach ($taskName in $TaskNames) {
        if (Test-TaskExists -TaskName $taskName) {
            $res = Invoke-Native -Exe $schtasks -Arguments @('/delete', '/tn', $taskName, '/f')
            if ($res.ExitCode -ne 0) {
                throw "schtasks /delete failed for '$taskName' (exit $($res.ExitCode)): $($res.Output)"
            }
        }
    }
    Remove-PathWithRd -Path $RootPath
}

function Get-ProgramFilesRoots {
    $roots = New-Object System.Collections.Generic.List[string]
    try {
        $hklm64 = [Microsoft.Win32.RegistryKey]::OpenBaseKey(
            [Microsoft.Win32.RegistryHive]::LocalMachine,
            [Microsoft.Win32.RegistryView]::Registry64
        )
        try {
            $sub = $hklm64.OpenSubKey('SOFTWARE\Microsoft\Windows\CurrentVersion')
            if ($null -ne $sub) {
                try {
                    foreach ($valName in @('ProgramFilesDir', 'ProgramFilesDir (x86)')) {
                        $val = $sub.GetValue($valName)
                        if ($val -is [string] -and (-not [string]::IsNullOrWhiteSpace($val))) {
                            $norm = Trim-TrailingSep -Path ([IO.Path]::GetFullPath($val))
                            $seen = $false
                            foreach ($existing in $roots) {
                                if ($existing.Equals($norm, [StringComparison]::OrdinalIgnoreCase)) { $seen = $true }
                            }
                            if (-not $seen) { [void]$roots.Add($norm) }
                        }
                    }
                } finally {
                    $sub.Dispose()
                }
            }
        } finally {
            $hklm64.Dispose()
        }
    } catch { }

    try {
        $x86 = [Environment]::GetFolderPath('ProgramFilesX86')
        if (-not [string]::IsNullOrWhiteSpace($x86)) {
            $norm = Trim-TrailingSep -Path ([IO.Path]::GetFullPath($x86))
            $seen = $false
            foreach ($existing in $roots) {
                if ($existing.Equals($norm, [StringComparison]::OrdinalIgnoreCase)) { $seen = $true }
            }
            if (-not $seen) { [void]$roots.Add($norm) }
        }
    } catch { }

    return $roots.ToArray()
}

function Test-InProgramFiles {
    param([string]$Dir)
    if ([string]::IsNullOrWhiteSpace($Dir)) { return $false }
    $raw = $Dir.Trim()
    if ($raw.Contains('"')) { return $false }
    # Require an explicit drive-rooted path; reject relative, drive-relative, and UNC paths.
    if ($raw -notmatch '^[A-Za-z]:[\\/]') { return $false }
    try {
        $full = Trim-TrailingSep -Path ([IO.Path]::GetFullPath($raw))
        $roots = Get-ProgramFilesRoots
        if ($roots.Length -eq 0) { return $false }

        $matchedRoot = $null
        foreach ($pfRoot in $roots) {
            $prefix = $pfRoot + '\'
            if ($full.Length -gt $prefix.Length -and $full.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
                $matchedRoot = $pfRoot
                break
            }
        }
        if ($null -eq $matchedRoot) { return $false }

        # Verify Program Files itself and every existing component down to $full is a real directory
        # with no ReparsePoint along the path.
        $rootAttrs = Get-RawAttributes -Path $matchedRoot
        if ($null -eq $rootAttrs) { return $false }
        if (($rootAttrs -band [IO.FileAttributes]::Directory) -eq 0) { return $false }
        if (($rootAttrs -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return $false }

        $rel = $full.Substring($matchedRoot.Length + 1)
        $cur = $matchedRoot
        foreach ($segment in $rel.Split('\')) {
            if ([string]::IsNullOrWhiteSpace($segment)) { return $false }
            $cur = Join-Path $cur $segment
            $attrs = Get-RawAttributes -Path $cur
            if ($null -eq $attrs) { break }
            if (($attrs -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return $false }
            if (($attrs -band [IO.FileAttributes]::Directory) -eq 0) { return $false }
        }
        return $true
    } catch {
        return $false
    }
}

function Test-TaskExists {
    param([string]$TaskName)
    $schtasks = Join-Path $script:SystemDir 'schtasks.exe'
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
        $schtasks = Join-Path $script:SystemDir 'schtasks.exe'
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
    if ([string]::IsNullOrWhiteSpace($script:SystemDir)) {
        throw "Could not determine Windows system directory"
    }
    if ([string]::IsNullOrWhiteSpace($Root)) {
        $progData = [Environment]::GetFolderPath('CommonApplicationData')
        if ([string]::IsNullOrWhiteSpace($progData)) {
            throw "Could not determine CommonApplicationData folder"
        }
        $Root = Join-Path $progData 'RustPDF'
    }
    $Root = Trim-TrailingSep -Path $Root
    $InstallDir = Trim-TrailingSep -Path $InstallDir

    $serviceTask = $TaskPrefix + 'Update'
    $reminderTask = $TaskPrefix + 'Update Reminder'

    if ($Action -eq 'CheckDir') {
        if (Test-InProgramFiles -Dir $InstallDir) {
            exit 0
        }
        exit 3
    }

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
        Remove-UpdateTasksAndRoot -TaskNames @($serviceTask, $reminderTask) -RootPath $Root
        exit 0
    }

    if ($Action -eq 'Install') {
        if ([string]::IsNullOrWhiteSpace($InstallDir)) {
            throw "Install requires -InstallDir"
        }
        if ($InstallDir.Contains('"')) {
            throw "InstallDir must not contain quotes"
        }

        if (-not (Test-InProgramFiles -Dir $InstallDir)) {
            Remove-UpdateTasksAndRoot -TaskNames @($serviceTask, $reminderTask) -RootPath $Root
            Write-Output 'outside Program Files: no update tasks'
            exit 0
        }

        $updates = Join-Path $Root 'updates'
        $requests = Join-Path $Root 'requests'

        $wasTrustedBefore = Test-PreExistingTreeTrusted -RootPath $Root -UpdatesPath $updates -RequestsPath $requests

        if ($wasTrustedBefore) {
            # Already trusted: never rewrite existing ACLs or ownership; only create missing subdirs
            # with protected SDDL from creation and clean contents unless -KeepExisting is set.
            if (-not [IO.Directory]::Exists($updates)) {
                Set-StateFolder -Path $updates -Sddl $script:BaseDirSddl
            }
            if (-not [IO.Directory]::Exists($requests)) {
                Set-StateFolder -Path $requests -Sddl $script:RequestsDirSddl
            }
            if (-not $KeepExisting) {
                Clear-SubdirContents -UpdatesPath $updates -RequestsPath $requests
            }
        } else {
            # Missing or untrusted: unlink any junction/file at Root, then atomically lock Root
            # with D:PAI before touching subdirectories, lock subdirs with D:PAI, and purge all
            # untrusted contents (including update.json), even when -KeepExisting is set.
            Remove-IfLinkOrFile -Path $Root
            Set-StateFolder -Path $Root -Sddl $script:BaseDirSddl

            Remove-IfLinkOrFile -Path $updates
            Remove-IfLinkOrFile -Path $requests
            foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($Root)) {
                $ea = Get-RawAttributes -Path $entry
                if ($null -ne $ea -and (($ea -band [IO.FileAttributes]::ReparsePoint) -ne 0)) {
                    Remove-IfLinkOrFile -Path $entry
                }
            }

            Set-StateFolder -Path $updates -Sddl $script:BaseDirSddl
            Set-StateFolder -Path $requests -Sddl $script:RequestsDirSddl

            foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($Root)) {
                $name = [IO.Path]::GetFileName($entry)
                if ($name -ieq 'updates' -or $name -ieq 'requests') {
                    continue
                }
                Remove-OrRelockEntry -Path $entry
            }
            Clear-SubdirContents -UpdatesPath $updates -RequestsPath $requests
        }

        # Verify owner and ACL of Root, updates, requests, and any remaining files before registering tasks.
        if (-not (Test-PreExistingTreeTrusted -RootPath $Root -UpdatesPath $updates -RequestsPath $requests)) {
            throw "Final owner/ACL verification failed for '$Root'"
        }
        if (-not ([IO.Directory]::Exists($updates) -and [IO.Directory]::Exists($requests))) {
            throw "Required subdirectories missing under '$Root'"
        }

        # Register both scheduled tasks (leave existing intact when -KeepExisting).
        $svcXml = Build-ServiceTaskXml -ExeDir $InstallDir
        $remXml = Build-ReminderTaskXml -ExeDir $InstallDir
        Register-TaskFromXml -TaskName $serviceTask -XmlContent $svcXml -KeepIfPresent:$KeepExisting.IsPresent
        Register-TaskFromXml -TaskName $reminderTask -XmlContent $remXml -KeepIfPresent:$KeepExisting.IsPresent

        # Ensure Authenticated Users have Read + Execute (0x1200a9) on the Update task.
        Grant-AuthenticatedUsersRun -TaskName $serviceTask
        exit 0
    }

    throw "Unsupported action: $Action"
} catch {
    Write-Output ("setup-update failed: " + $_.Exception.Message)
    exit 1
}
