$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
try {
    $request = [Console]::In.ReadToEnd() | ConvertFrom-Json
    if ($request.runId -cnotmatch '^[0-9a-f]{32}$') { throw 'Invalid Desktop Session run ID.' }
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    if (![Security.Principal.WindowsPrincipal]::new($identity).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator
    )) {
        throw 'Restart MaaEnd as administrator to start Endfield in Desktop Session.'
    }
    $root = Split-Path -Parent $PSScriptRoot
    $paraDesk = Join-Path $PSScriptRoot 'ParaDesk\ParaDesk.exe'
    if (!(Test-Path -LiteralPath $paraDesk -PathType Leaf)) {
        throw 'The packaged Child Session component (ParaDesk.exe) is missing.'
    }
    $probeOutput = & $paraDesk --probe --json | Out-String
    $probeExitCode = $LASTEXITCODE
    if ($probeExitCode -notin @(0, 2)) {
        throw "ParaDesk environment check failed (exit code $probeExitCode)."
    }
    try { $probe = ConvertFrom-Json $probeOutput -ErrorAction Stop }
    catch { throw 'ParaDesk returned an invalid environment report.' }
    if ($probe.readyToStart -isnot [bool] -or $probe.blocked -isnot [bool] -or $probe.needsSetup -isnot [bool]) {
        throw 'ParaDesk returned an incomplete environment report.'
    }

    $nextAction = if ($probe.nextAction) { $probe.nextAction } else { 'Check the ParaDesk diagnostics.' }
    if ($probe.blocked -or (!$probe.readyToStart -and !$probe.needsSetup)) {
        throw $nextAction
    }

    $instance = $request.config.instances | Where-Object id -eq $request.instanceId | Select-Object -First 1
    $launch = $instance.tasks | Where-Object taskName -eq '__MXU_PRETASK__LaunchGamePC' | Select-Object -First 1
    if (!$launch) { throw 'The selected task list is missing the Launch Game (PC) pretask.' }
    $foreignGame = Get-Process Endfield -ErrorAction SilentlyContinue |
        Where-Object SessionId -eq ([Diagnostics.Process]::GetCurrentProcess().SessionId)
    if ($foreignGame) { throw 'Close Endfield on the main desktop before starting it in Desktop Session.' }

    $lock = [Threading.Mutex]::new($false, 'Local\MaaEndChildSessionLaunch')
    $acquired = $false
    try {
        try { $acquired = $lock.WaitOne(0) }
        catch [Threading.AbandonedMutexException] { $acquired = $true }
        if (!$acquired) { throw 'A Desktop Session launch is already in progress.' }

        $currentSession = [Diagnostics.Process]::GetCurrentProcess().SessionId
        if (!(Get-Process ParaDesk -ErrorAction SilentlyContinue | Where-Object SessionId -eq $currentSession)) {
            Start-Process -FilePath $paraDesk -ArgumentList '--minimized'
        }
        $ready = $false
        for ($attempt = 0; $attempt -lt 20; $attempt++) {
            $status = & $paraDesk --status --json | Out-String
            if ($LASTEXITCODE -eq 0 -and (ConvertFrom-Json $status).running) {
                $ready = $true
                break
            }
            Start-Sleep -Milliseconds 250
        }
        if (!$ready) { throw 'ParaDesk did not respond to the status command. Open ParaDesk and check its diagnostics.' }
        if ($probe.needsSetup) {
            & $paraDesk --show --json | Out-Null
            throw $nextAction
        }

        $viewOnly = if ($request.config.settings.allowChildSessionInput -eq $true) { 'off' } else { 'on' }
        $guardStatus = & $paraDesk --view-only $viewOnly --json | Out-String
        if ($LASTEXITCODE -ne 0) { throw "Could not set Desktop Session input mode. $guardStatus" }
        $connection = & $paraDesk --start --wait --json | Out-String
        $connectionExitCode = $LASTEXITCODE
        if ($connectionExitCode -ne 0) {
            $reason = $connection.Trim()
            try {
                $response = ConvertFrom-Json $connection -ErrorAction Stop
                if ($response.message) { $reason = $response.message }
            } catch {
                # Preserve the original output if ParaDesk did not return JSON.
            }
            if ($connectionExitCode -eq 2) {
                # ParaDesk reports NotReady for both missing setup and unsupported environments.
                & $paraDesk --show --json | Out-Null
                throw "Desktop Session is not ready. $reason Open ParaDesk for setup or diagnostics, then retry in MaaEnd."
            }
            throw "Could not open Desktop Session. $reason"
        }

        # Preview layout is optional. Older ParaDesk builds can still run the queue.
        $compactOutput = & $paraDesk --compact-preview --json | Out-String
        if ($LASTEXITCODE -ne 0) {
            [Console]::Error.WriteLine("Could not compact the Desktop Session preview. $($compactOutput.Trim())")
        }

        Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
public static class MaaEndChildSession {
    [DllImport("wtsapi32.dll", SetLastError = true)]
    public static extern bool WTSGetChildSessionId(out uint sessionId);
}
'@
        [uint32]$sessionId = 0
        if (![MaaEndChildSession]::WTSGetChildSessionId([ref]$sessionId) -or
            $sessionId -eq 0 -or $sessionId -eq [uint32]::MaxValue -or $sessionId -eq $currentSession) {
            throw 'Windows did not report a separate Child Session.'
        }

        $exeName = [IO.Path]::GetFileName($request.exe)
        $exeProcess = [IO.Path]::GetFileNameWithoutExtension($exeName)
        if (Get-Process -Name $exeProcess -ErrorAction SilentlyContinue | Where-Object SessionId -eq $sessionId) {
            throw 'MaaEnd is already open in Desktop Session. Close it there before starting another queue.'
        }

        $childRoot = Join-Path $PSScriptRoot 'Runtime'
        New-Item -ItemType Directory -Path $childRoot -Force | Out-Null
        foreach ($name in @($exeName, 'interface.json')) {
            Copy-Item -LiteralPath (Join-Path $root $name) -Destination $childRoot -Force
        }
        foreach ($dir in Get-ChildItem -LiteralPath $root -Directory) {
            if ($dir.Name -notmatch '^(agent|cloud-shell|locales|maafw|resource(?:_.+)?|tasks)$') { continue }
            & robocopy.exe $dir.FullName (Join-Path $childRoot $dir.Name) /E /XJ /R:1 /W:1 /NFL /NDL /NJH /NJS /NP | Out-Null
            if ($LASTEXITCODE -ge 8) { throw "Could not copy runtime directory $($dir.Name)." }
        }
        $originalData = Join-Path $root 'data'
        $childData = Join-Path $childRoot 'data'
        if ((Test-Path -LiteralPath $originalData) -and !(Test-Path -LiteralPath $childData)) {
            Copy-Item -LiteralPath $originalData -Destination $childData -Recurse
        }
        $childConfig = Join-Path $childRoot 'config'
        New-Item -ItemType Directory -Path $childConfig -Force | Out-Null
        $launch.enabled = $true
        $launch | Add-Member -NotePropertyName enabledByController -NotePropertyValue @{ "Win32-Front" = $true } -Force
        foreach ($saved in $request.config.instances) {
            $saved | Add-Member -NotePropertyName schedulePolicies -NotePropertyValue @() -Force
        }
        foreach ($entry in @{
            runInChildSession = $false
            autoStartInstanceId = $instance.id
            autoRunOnLaunch = $false
            webServerEnabled = $false
        }.GetEnumerator()) {
            $request.config.settings | Add-Member -NotePropertyName $entry.Key -NotePropertyValue $entry.Value -Force
        }
        [IO.File]::WriteAllText(
            (Join-Path $childConfig 'mxu-MaaEnd.json'),
            ($request.config | ConvertTo-Json -Depth 100),
            [Text.UTF8Encoding]::new($false)
        )

        $exe = Join-Path $childRoot $exeName
        $scheduler = New-Object -ComObject 'Schedule.Service'
        $scheduler.Connect()
        $folder = $scheduler.GetFolder('\')
        $task = $scheduler.NewTask(0)
        $task.Principal.UserId = $identity.Name
        $task.Principal.LogonType = 3
        $task.Principal.RunLevel = 1
        $task.Settings.DisallowStartIfOnBatteries = $false
        $task.Settings.StopIfGoingOnBatteries = $false
        $task.Settings.ExecutionTimeLimit = 'PT0S'
        $task.Settings.Hidden = $true
        $action = $task.Actions.Create(0)
        $action.Path = $exe
        $action.WorkingDirectory = $childRoot
        $action.Arguments = "--autostart --quit-after-run --child-session-run $($request.runId)"
        $registrationName = 'MaaEnd-ChildSession-' + [guid]::NewGuid().ToString('N')
        $registration = $folder.RegisterTaskDefinition($registrationName, $task, 2, $identity.Name, $null, 3, $null)
        try {
            [uint32]$verifiedSession = 0
            if (![MaaEndChildSession]::WTSGetChildSessionId([ref]$verifiedSession) -or $verifiedSession -ne $sessionId) {
                throw 'The Child Session changed before launch.'
            }
            # TASK_RUN_USE_SESSION_ID | TASK_RUN_USER_SID
            [void]$registration.RunEx($null, 12, [int]$sessionId, $identity.User.Value)
            for ($attempt = 0; $attempt -lt 60; $attempt++) {
                $instanceProcess = Get-Process -Name $exeProcess -ErrorAction SilentlyContinue |
                    Where-Object { $_.SessionId -eq $sessionId -and $_.Path -eq $exe } |
                    Select-Object -First 1
                if ($instanceProcess) {
                    [Console]::Out.WriteLine($instanceProcess.Id)
                    exit 0
                }
                Start-Sleep -Milliseconds 250
            }
            throw 'MaaEnd did not start in the requested Child Session.'
        }
        finally { $folder.DeleteTask($registrationName, 0) }
    }
    finally {
        if ($acquired) { $lock.ReleaseMutex() }
        $lock.Dispose()
    }
}
catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
