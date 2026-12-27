# Tests src-tauri/nsis/setup-update.ps1 in an isolated temp folder and random TaskPrefix.
# Non-admin checks always run; admin checks print SKIP and exit 0 when not elevated.
# Compatible with Windows PowerShell 5.1 (64-bit and 32-bit); ASCII only.

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$setupScript = Join-Path $repoRoot 'src-tauri\nsis\setup-update.ps1'
if (-not (Test-Path -LiteralPath $setupScript)) {
    Write-Host "FAIL: setup script not found at $setupScript" -ForegroundColor Red
    exit 1
}

$script:failures = 0

function Assert-True {
    param([bool]$Condition, [string]$Message)
    if ($Condition) {
        Write-Host "PASS: $Message" -ForegroundColor Green
    } else {
        Write-Host "FAIL: $Message" -ForegroundColor Red
        $script:failures++
    }
}

function Get-TaskSddl {
    param([string]$TaskName)
    $svc = New-Object -ComObject Schedule.Service
    $svc.Connect()
    return $svc.GetFolder('\').GetTask($TaskName).GetSecurityDescriptor(7)
}

function Test-TaskExists {
    param([string]$TaskName)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & "$env:SystemRoot\System32\schtasks.exe" /query /tn $TaskName *> $null
        return ($LASTEXITCODE -eq 0)
    } finally {
        $ErrorActionPreference = $prev
    }
}

function Remove-TestTree {
    param([string]$Path)
    $attrs = $null
    try {
        $attrs = [IO.File]::GetAttributes($Path)
    } catch {
        return
    }
    $isReparse = (($attrs -band [IO.FileAttributes]::ReparsePoint) -ne 0)
    $isDir = (($attrs -band [IO.FileAttributes]::Directory) -ne 0)
    if ($isReparse) {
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
        Remove-TestTree -Path $entry
    }
    if (($attrs -band [IO.FileAttributes]::ReadOnly) -ne 0) {
        [IO.File]::SetAttributes($Path, ($attrs -band (-bnot [IO.FileAttributes]::ReadOnly)))
    }
    [IO.Directory]::Delete($Path, $false)
}

$runId = [guid]::NewGuid().ToString('N').Substring(0, 8)
$tempBase = Join-Path ([IO.Path]::GetTempPath()) ("rustpdf-setup-test-" + $runId)
$taskPrefix = "RustPDF-Test-$runId "
$serviceTask = $taskPrefix + 'Update'
$reminderTask = $taskPrefix + 'Update Reminder'
$outTaskPrefix = "RustPDF-Out-$runId "
$outServiceTask = $outTaskPrefix + 'Update'
$outReminderTask = $outTaskPrefix + 'Update Reminder'

function Get-MachineProgramFiles64 {
    $hklm64 = [Microsoft.Win32.RegistryKey]::OpenBaseKey(
        [Microsoft.Win32.RegistryHive]::LocalMachine,
        [Microsoft.Win32.RegistryView]::Registry64
    )
    try {
        $sub = $hklm64.OpenSubKey('SOFTWARE\Microsoft\Windows\CurrentVersion')
        try {
            return ([string]$sub.GetValue('ProgramFilesDir')).TrimEnd('\')
        } finally {
            $sub.Dispose()
        }
    } finally {
        $hklm64.Dispose()
    }
}

$pf64 = Get-MachineProgramFiles64
$pf86 = ([Environment]::GetFolderPath('ProgramFilesX86')).TrimEnd('\')
$pfDrive = $pf64.Substring(0, 1).ToUpperInvariant()
$otherDrive = if ($pfDrive -eq 'D') { 'E' } else { 'D' }

$shells = @(
    @{ Label = 'PowerShell 64-bit'; Exe = "$env:WINDIR\System32\WindowsPowerShell\v1.0\powershell.exe" },
    @{ Label = 'PowerShell 32-bit'; Exe = "$env:WINDIR\SysWOW64\WindowsPowerShell\v1.0\powershell.exe" }
)

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
$isAdmin = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

try {
    [IO.Directory]::CreateDirectory($tempBase) | Out-Null

    # --- Non-admin tests: EmitXml with spaces and '&' in InstallDir ---
    $specialInstallDir = 'C:\Program Files\Rust & PDF App'
    $expectedCommand = '"' + $specialInstallDir + '\rustpdf.exe"'

    foreach ($sh in $shells) {
        if (-not (Test-Path -LiteralPath $sh.Exe)) {
            continue
        }
        $outDir = Join-Path $tempBase ("xml-" + ($sh.Label -replace '[^A-Za-z0-9]', '-'))
        $out = & $sh.Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
            -Action EmitXml -InstallDir $specialInstallDir -OutDir $outDir 2>&1
        $code = $LASTEXITCODE
        Assert-True ($code -eq 0) ("EmitXml exits 0 under " + $sh.Label + " (" + ($out -join '; ') + ")")

        $svcXmlPath = Join-Path $outDir 'update.xml'
        $remXmlPath = Join-Path $outDir 'update-reminder.xml'
        Assert-True (Test-Path -LiteralPath $svcXmlPath) ("update.xml created under " + $sh.Label)
        Assert-True (Test-Path -LiteralPath $remXmlPath) ("update-reminder.xml created under " + $sh.Label)

        if ((Test-Path -LiteralPath $svcXmlPath) -and (Test-Path -LiteralPath $remXmlPath)) {
            [xml]$svcXml = [IO.File]::ReadAllText($svcXmlPath)
            Assert-True ($svcXml.Task.RegistrationInfo.Description -eq 'Checks for new versions of RustPDF and installs them.') ("Update description under " + $sh.Label)
            Assert-True ($svcXml.Task.Principals.Principal.UserId -eq 'S-1-5-18') ("Update principal is SYSTEM under " + $sh.Label)
            Assert-True ($svcXml.Task.Principals.Principal.RunLevel -eq 'HighestAvailable') ("Update RunLevel is HighestAvailable under " + $sh.Label)
            Assert-True ($svcXml.Task.Triggers.BootTrigger.Enabled -eq 'true') ("Update BootTrigger enabled under " + $sh.Label)
            Assert-True ($svcXml.Task.Triggers.TimeTrigger.StartBoundary -eq '2000-01-01T00:00:00') ("Update TimeTrigger StartBoundary under " + $sh.Label)
            Assert-True ($svcXml.Task.Triggers.TimeTrigger.Repetition.Interval -eq 'PT6H') ("Update TimeTrigger Interval PT6H under " + $sh.Label)
            Assert-True ($svcXml.Task.Settings.MultipleInstancesPolicy -eq 'IgnoreNew') ("Update MultipleInstancesPolicy IgnoreNew under " + $sh.Label)
            Assert-True ($svcXml.Task.Settings.DisallowStartIfOnBatteries -eq 'false') ("Update runs on batteries under " + $sh.Label)
            Assert-True ($svcXml.Task.Settings.StopIfGoingOnBatteries -eq 'false') ("Update stays running on batteries under " + $sh.Label)
            Assert-True ($svcXml.Task.Settings.StartWhenAvailable -eq 'true') ("Update StartWhenAvailable under " + $sh.Label)
            Assert-True ($svcXml.Task.Settings.ExecutionTimeLimit -eq 'PT1H') ("Update ExecutionTimeLimit PT1H under " + $sh.Label)
            Assert-True ($svcXml.Task.Actions.Exec.Command -eq $expectedCommand) ("Update Command preserves spaces and & under " + $sh.Label)
            Assert-True ($svcXml.Task.Actions.Exec.Arguments -eq 'update-service') ("Update Arguments update-service under " + $sh.Label)

            [xml]$remXml = [IO.File]::ReadAllText($remXmlPath)
            Assert-True ($remXml.Task.RegistrationInfo.Description -eq 'Tells you when a new version of RustPDF is ready.') ("Reminder description under " + $sh.Label)
            Assert-True ($remXml.Task.Principals.Principal.GroupId -eq 'S-1-5-32-545') ("Reminder principal GroupId Users under " + $sh.Label)
            Assert-True ($remXml.Task.Principals.Principal.RunLevel -eq 'LeastPrivilege') ("Reminder RunLevel LeastPrivilege under " + $sh.Label)
            Assert-True ($remXml.Task.Triggers.LogonTrigger.Enabled -eq 'true') ("Reminder LogonTrigger enabled under " + $sh.Label)
            Assert-True ($remXml.Task.Triggers.LogonTrigger.Delay -eq 'PT3M') ("Reminder LogonTrigger Delay PT3M under " + $sh.Label)
            Assert-True ($remXml.Task.Settings.AllowStartOnDemand -eq 'true') ("Reminder AllowStartOnDemand under " + $sh.Label)
            Assert-True ($remXml.Task.Settings.MultipleInstancesPolicy -eq 'IgnoreNew') ("Reminder MultipleInstancesPolicy IgnoreNew under " + $sh.Label)
            Assert-True ($remXml.Task.Settings.ExecutionTimeLimit -eq 'PT12H') ("Reminder ExecutionTimeLimit PT12H under " + $sh.Label)
            Assert-True ($remXml.Task.Actions.Exec.Command -eq $expectedCommand) ("Reminder Command preserves spaces and & under " + $sh.Label)
            Assert-True ($remXml.Task.Actions.Exec.Arguments -eq 'update-prompt') ("Reminder Arguments update-prompt under " + $sh.Label)
        }
    }

    # Missing -InstallDir for EmitXml must exit 1.
    $badOut = & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action EmitXml -OutDir (Join-Path $tempBase 'xml-bad') 2>&1
    Assert-True ($LASTEXITCODE -eq 1) ("EmitXml without -InstallDir exits 1 (" + ($badOut -join '; ') + ")")

    # Source must never use icacls /reset (which briefly re-enables inherited ProgramData write ACLs).
    $scriptText = [IO.File]::ReadAllText($setupScript)
    Assert-True (-not ($scriptText -imatch '/reset')) "setup-update.ps1 source does not contain /reset"
    Assert-True (-not ($scriptText -imatch '\$env:(ProgramData|SystemRoot|WINDIR)\b')) "setup-update.ps1 resolves ProgramData and SystemDirectory via .NET APIs, not env vars"

    # --- Non-admin tests: CheckDir on 64-bit and 32-bit PowerShell ---
    $checkCases = @(
        @{ Dir = (Join-Path $pf64 'RustPDF'); Expected = 0; Label = 'PF64\RustPDF' },
        @{ Dir = ((Join-Path $pf64 'RustPDF').ToLowerInvariant() + '\'); Expected = 0; Label = 'lowercase PF64\rustpdf\' },
        @{ Dir = $pf64; Expected = 3; Label = 'PF64 itself' },
        @{ Dir = ($pf64 + 'X\RustPDF'); Expected = 3; Label = 'PF64X\RustPDF prefix trap' },
        @{ Dir = ($pf64 + '\..\RustPDF'); Expected = 3; Label = 'PF64\..\RustPDF traversal' },
        @{ Dir = ($otherDrive + ':\RustPDF'); Expected = 3; Label = 'other drive root' },
        @{ Dir = 'RustPDF'; Expected = 3; Label = 'relative path' }
    )
    if (-not [string]::IsNullOrWhiteSpace($pf86)) {
        $checkCases = @(
            $checkCases[0],
            @{ Dir = (Join-Path $pf86 'RustPDF'); Expected = 0; Label = 'PF86\RustPDF' }
        ) + $checkCases[1..($checkCases.Length - 1)]
    }
    foreach ($sh in $shells) {
        if (-not (Test-Path -LiteralPath $sh.Exe)) {
            continue
        }
        $escapedScript = $setupScript.Replace("'", "''")
        foreach ($c in $checkCases) {
            # Use -Command with single-quoted literal so PowerShell 5.1 does not mangle a trailing
            # backslash inside a quoted argument ("...\" -> literal quote).
            $escapedDir = $c.Dir.Replace("'", "''")
            $cmdLine = "& '$escapedScript' -Action CheckDir -InstallDir '$escapedDir'; exit `$LASTEXITCODE"
            & $sh.Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command $cmdLine *> $null
            $code = $LASTEXITCODE
            Assert-True ($code -eq $c.Expected) ("CheckDir $($c.Label) under $($sh.Label): expected $($c.Expected), got $code")
        }
    }

    if (-not $isAdmin) {
        Write-Host "SKIP: admin tests require Administrator privileges (pre-created root ACL reset, junction replacement, task SDDL ACE)."
        if ($script:failures -gt 0) {
            Write-Host "test-setup-update: $($script:failures) failure(s)" -ForegroundColor Red
            exit 1
        }
        Write-Host "test-setup-update: non-admin checks passed (admin checks skipped)" -ForegroundColor Green
        exit 0
    }

    # Use a path inside Program Files (need not exist on disk) so Install creates tasks.
    $installDir = Join-Path $pf64 ("RustPDF-Test-" + $runId)

    # --- Admin test 1: pre-created Root with Everyone:F and stray files ---
    $root1 = Join-Path $tempBase 'root-precreated'
    $updates1 = Join-Path $root1 'updates'
    $requests1 = Join-Path $root1 'requests'
    [IO.Directory]::CreateDirectory($updates1) | Out-Null
    [IO.Directory]::CreateDirectory($requests1) | Out-Null
    [IO.File]::WriteAllText((Join-Path $updates1 'stray.exe'), 'evil')
    [IO.File]::WriteAllText((Join-Path $requests1 'install'), '')
    [IO.File]::WriteAllText((Join-Path $requests1 'auto-off'), '')
    & "$env:SystemRoot\System32\icacls.exe" $root1 /grant "*S-1-1-0:(OI)(CI)F" /T /Q *> $null
    if ($LASTEXITCODE -ne 0) { throw "icacls seed Everyone failed" }

    $out = & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action Install -InstallDir $installDir -Root $root1 -TaskPrefix $taskPrefix 2>&1
    Assert-True ($LASTEXITCODE -eq 0) ("Install on pre-created root exits 0 (" + ($out -join '; ') + ")")

    foreach ($dirToCheck in @($root1, $updates1, $requests1)) {
        $acl = Get-Acl -LiteralPath $dirToCheck
        $ownerSid = $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value
        Assert-True ($ownerSid -eq 'S-1-5-32-544') ("Owner of $dirToCheck is Administrators (got $ownerSid)")
        $hasEveryone = $false
        foreach ($rule in $acl.Access) {
            $sid = $rule.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value
            if ($sid -eq 'S-1-1-0') { $hasEveryone = $true }
        }
        Assert-True (-not $hasEveryone) ("No Everyone ACE remains on $dirToCheck")
    }
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $updates1 'stray.exe'))) "Stray file in updates is removed"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $requests1 'install'))) "Stale install marker in requests is removed"
    Assert-True (Test-Path -LiteralPath (Join-Path $requests1 'auto-off')) "requests\\auto-off is preserved"

    # Verify Users on requests can create/delete files (WD, DC) but cannot create subdirectories (AD).
    $reqAcl = Get-Acl -LiteralPath $requests1
    $usersMask = 0
    foreach ($rule in $reqAcl.Access) {
        $sid = $rule.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value
        if ($sid -eq 'S-1-5-32-545' -and $rule.AccessControlType -eq [Security.AccessControl.AccessControlType]::Allow) {
            $usersMask = $usersMask -bor ([int]$rule.FileSystemRights)
        }
    }
    $flagWD = [int][Security.AccessControl.FileSystemRights]::CreateFiles
    $flagAD = [int][Security.AccessControl.FileSystemRights]::CreateDirectories
    $flagDC = [int][Security.AccessControl.FileSystemRights]::DeleteSubdirectoriesAndFiles
    Assert-True ((($usersMask -band $flagWD) -ne 0) -and (($usersMask -band $flagDC) -ne 0) -and (($usersMask -band $flagAD) -eq 0)) "Users on requests has WD+DC without AD"

    # KeepExisting preserves files AND leaves explicit trusted ACLs untouched on an already-trusted tree.
    $keepExe = Join-Path $updates1 'keep.exe'
    $trialMarker = Join-Path $root1 'kenh-thu'
    [IO.File]::WriteAllText($keepExe, 'ok')
    [IO.File]::WriteAllText((Join-Path $requests1 'check'), '')
    [IO.File]::WriteAllText($trialMarker, '')
    $explicitAdminRule = New-Object Security.AccessControl.FileSystemAccessRule(
        (New-Object Security.Principal.SecurityIdentifier 'S-1-5-32-544'),
        [Security.AccessControl.FileSystemRights]::ReadAndExecute,
        [Security.AccessControl.AccessControlType]::Allow
    )
    $keepAclBefore = [IO.File]::GetAccessControl($keepExe)
    $keepAclBefore.AddAccessRule($explicitAdminRule)
    [IO.File]::SetAccessControl($keepExe, $keepAclBefore)

    & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action Install -InstallDir $installDir -Root $root1 -TaskPrefix $taskPrefix -KeepExisting *> $null
    Assert-True ($LASTEXITCODE -eq 0) "Install -KeepExisting exits 0"
    Assert-True (Test-Path -LiteralPath $keepExe) "KeepExisting preserves updates file"
    Assert-True (Test-Path -LiteralPath (Join-Path $requests1 'check')) "KeepExisting preserves requests file"
    Assert-True (Test-Path -LiteralPath $trialMarker) "KeepExisting preserves root kenh-thu marker"
    $hasExplicitAdminAce = $false
    foreach ($rule in ([IO.File]::GetAccessControl($keepExe)).GetAccessRules($true, $false, [Security.Principal.SecurityIdentifier])) {
        if ($rule.IdentityReference.Value -eq 'S-1-5-32-544' -and (-not $rule.IsInherited)) {
            $hasExplicitAdminAce = $true
        }
    }
    Assert-True $hasExplicitAdminAce "Trusted tree Install -KeepExisting leaves explicit Administrators ACE on updates\\keep.exe intact"

    # --- Admin test 2: Root is a junction to a target folder with files ---
    $victim = Join-Path $tempBase 'victim-target'
    [IO.Directory]::CreateDirectory($victim) | Out-Null
    $victimFile = Join-Path $victim 'keep.txt'
    [IO.File]::WriteAllText($victimFile, 'do-not-delete')

    $root2 = Join-Path $tempBase 'root-junction'
    & cmd.exe /c mklink /J "$root2" "$victim" *> $null
    if ($LASTEXITCODE -ne 0) { throw "mklink /J failed for root2" }

    $out = & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action Install -InstallDir $installDir -Root $root2 -TaskPrefix $taskPrefix 2>&1
    Assert-True ($LASTEXITCODE -eq 0) ("Install replaces junction root (" + ($out -join '; ') + ")")
    $attrs2 = [IO.File]::GetAttributes($root2)
    Assert-True ((($attrs2 -band [IO.FileAttributes]::Directory) -ne 0) -and (($attrs2 -band [IO.FileAttributes]::ReparsePoint) -eq 0)) "Root is a real directory after Install"
    Assert-True ((Test-Path -LiteralPath $victimFile) -and ([IO.File]::ReadAllText($victimFile) -eq 'do-not-delete')) "Junction target file untouched by Install"

    # Remove also removes only the junction without touching the target.
    $root3 = Join-Path $tempBase 'root-remove-junction'
    & cmd.exe /c mklink /J "$root3" "$victim" *> $null
    if ($LASTEXITCODE -ne 0) { throw "mklink /J failed for root3" }

    $out = & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action Remove -Root $root3 -TaskPrefix $taskPrefix 2>&1
    Assert-True ($LASTEXITCODE -eq 0) ("Remove on junction root exits 0 (" + ($out -join '; ') + ")")
    $root3Exists = $true
    try { [void][IO.File]::GetAttributes($root3) } catch { $root3Exists = $false }
    Assert-True (-not $root3Exists) "Remove deletes junction root"
    Assert-True ((Test-Path -LiteralPath $victimFile) -and ([IO.File]::ReadAllText($victimFile) -eq 'do-not-delete')) "Junction target file untouched by Remove"

    # --- Admin test 2b: Untrusted Root with foreign account ACE + fake update.json ---
    # Both Install and Install -KeepExisting must strip foreign ACEs and delete fake update.json.
    foreach ($mode in @('Install', 'KeepExisting')) {
        $rootFake = Join-Path $tempBase ("root-fake-" + $mode)
        [IO.Directory]::CreateDirectory($rootFake) | Out-Null
        $fakeState = Join-Path $rootFake 'update.json'
        [IO.File]::WriteAllText($fakeState, '{"ready":{"version":"9.9.9","file":"evil.exe","sha256":"' + ('a' * 64) + '","size":4}}')
        & "$env:SystemRoot\System32\icacls.exe" $rootFake /grant "*S-1-5-11:(OI)(CI)F" /T /Q *> $null
        if ($LASTEXITCODE -ne 0) { throw "icacls seed foreign ACE failed" }

        $argsList = @('-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', $setupScript,
            '-Action', 'Install', '-InstallDir', $installDir, '-Root', $rootFake, '-TaskPrefix', $taskPrefix)
        if ($mode -eq 'KeepExisting') { $argsList += '-KeepExisting' }
        $out = & $shells[0].Exe @argsList 2>&1
        Assert-True ($LASTEXITCODE -eq 0) ("Untrusted root ($mode) exits 0 (" + ($out -join '; ') + ")")
        Assert-True (-not (Test-Path -LiteralPath $fakeState)) ("Untrusted root ($mode) deletes fake update.json")

        $aclFake = Get-Acl -LiteralPath $rootFake
        $allowedSids = @('S-1-5-18', 'S-1-5-32-544', 'S-1-5-32-545')
        $onlyExpected = $true
        $usersWrite = $false
        $writeMask = [int64]0x500D0156
        foreach ($rule in $aclFake.Access) {
            $sid = $rule.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value
            if ($allowedSids -notcontains $sid) { $onlyExpected = $false }
            if ($sid -eq 'S-1-5-32-545') {
                $r = ([int64]([int]$rule.FileSystemRights)) -band [int64]0xFFFFFFFF
                if (($r -band $writeMask) -ne 0) { $usersWrite = $true }
            }
        }
        Assert-True ($onlyExpected -and (-not $usersWrite)) ("Untrusted root ($mode) leaves only SYSTEM, Administrators, and read-only Users")
    }

    # --- Admin test 2c: requests contains a junction to victim folder -> Remove leaves victim intact ---
    $rootNested = Join-Path $tempBase 'root-nested-junction'
    $reqNested = Join-Path $rootNested 'requests'
    [IO.Directory]::CreateDirectory($reqNested) | Out-Null
    $nestedLink = Join-Path $reqNested 'evil-link'
    & cmd.exe /c mklink /J "$nestedLink" "$victim" *> $null
    if ($LASTEXITCODE -ne 0) { throw "mklink /J failed for nestedLink" }

    $out = & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action Remove -Root $rootNested -TaskPrefix $taskPrefix 2>&1
    Assert-True ($LASTEXITCODE -eq 0) ("Remove with nested junction in requests exits 0 (" + ($out -join '; ') + ")")
    Assert-True (-not (Test-Path -LiteralPath $rootNested)) "Remove deletes Root containing nested junction"
    Assert-True ((Test-Path -LiteralPath $victimFile) -and ([IO.File]::ReadAllText($victimFile) -eq 'do-not-delete')) "Nested junction target file untouched by Remove"

    # --- Admin test 3: Task SDDL has exactly one AU ACE across 64-bit and 32-bit PowerShell ---
    foreach ($sh in $shells) {
        if (-not (Test-Path -LiteralPath $sh.Exe)) {
            continue
        }
        foreach ($round in 1, 2) {
            $out = & $sh.Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
                -Action Install -InstallDir $installDir -Root $root1 -TaskPrefix $taskPrefix 2>&1
            $code = $LASTEXITCODE
            $sddl = Get-TaskSddl -TaskName $serviceTask
            $count = ([regex]::Matches($sddl, '\(A;;0x1200a9;;;AU\)')).Count
            Assert-True ($code -eq 0 -and $count -eq 1) ("$($sh.Label) round ${round}: exit=$code, AU ACE count=$count")
        }
    }

    # --- Remove cleans tasks and real root ---
    & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action Remove -Root $root1 -TaskPrefix $taskPrefix *> $null
    Assert-True ($LASTEXITCODE -eq 0) "Remove on real root exits 0"
    Assert-True (-not (Test-TaskExists -TaskName $serviceTask)) "Update task removed"
    Assert-True (-not (Test-TaskExists -TaskName $reminderTask)) "Update Reminder task removed"
    Assert-True (-not (Test-Path -LiteralPath $root1)) "Real root removed"

    # --- Admin test 4: Install outside Program Files creates no tasks and removes existing ones ---
    $outsideDir = Join-Path $tempBase 'outside-app'
    $rootOut = Join-Path $tempBase 'root-outside'
    $out = & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action Install -InstallDir $outsideDir -Root $rootOut -TaskPrefix $outTaskPrefix 2>&1
    $outText = ($out | ForEach-Object { $_.ToString() }) -join ' '
    Assert-True ($LASTEXITCODE -eq 0 -and $outText.Contains('outside Program Files: no update tasks')) "Install outside Program Files exits 0 with notice ($outText)"
    Assert-True (-not (Test-TaskExists -TaskName $outServiceTask)) "Install outside Program Files creates no Update task"
    Assert-True (-not (Test-TaskExists -TaskName $outReminderTask)) "Install outside Program Files creates no Update Reminder task"
    Assert-True (-not (Test-Path -LiteralPath $rootOut)) "Install outside Program Files creates no Root folder"

    # Pre-create tasks & Root via Program Files install, then re-install outside Program Files with -KeepExisting.
    & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action Install -InstallDir $installDir -Root $rootOut -TaskPrefix $outTaskPrefix *> $null
    Assert-True ((Test-TaskExists -TaskName $outServiceTask) -and (Test-TaskExists -TaskName $outReminderTask)) "Pre-seeded tasks exist before outside-PF install"
    $out2 = & $shells[0].Exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $setupScript `
        -Action Install -InstallDir $outsideDir -Root $rootOut -TaskPrefix $outTaskPrefix -KeepExisting 2>&1
    $outText2 = ($out2 | ForEach-Object { $_.ToString() }) -join ' '
    Assert-True ($LASTEXITCODE -eq 0 -and $outText2.Contains('outside Program Files: no update tasks')) "Install -KeepExisting outside Program Files exits 0 with notice ($outText2)"
    Assert-True (-not (Test-TaskExists -TaskName $outServiceTask)) "Install -KeepExisting outside Program Files removes existing Update task"
    Assert-True (-not (Test-TaskExists -TaskName $outReminderTask)) "Install -KeepExisting outside Program Files removes existing Update Reminder task"
    Assert-True (-not (Test-Path -LiteralPath $rootOut)) "Install -KeepExisting outside Program Files removes existing Root"
} finally {
    if ($isAdmin) {
        $prev = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            & "$env:SystemRoot\System32\schtasks.exe" /delete /tn $serviceTask /f *> $null
            & "$env:SystemRoot\System32\schtasks.exe" /delete /tn $reminderTask /f *> $null
            & "$env:SystemRoot\System32\schtasks.exe" /delete /tn $outServiceTask /f *> $null
            & "$env:SystemRoot\System32\schtasks.exe" /delete /tn $outReminderTask /f *> $null
        } finally {
            $ErrorActionPreference = $prev
        }
    }
    Remove-TestTree -Path $tempBase
}

if ($script:failures -gt 0) {
    Write-Host "test-setup-update: $($script:failures) failure(s)" -ForegroundColor Red
    exit 1
}
Write-Host "test-setup-update: all checks passed" -ForegroundColor Green
exit 0
