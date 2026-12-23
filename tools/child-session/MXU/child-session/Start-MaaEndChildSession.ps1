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

        # 子会话由 MXU 内置的 RDP ActiveX 宿主提前建立（ensure_connected_hidden），
        # 这里不再依赖 ParaDesk，只负责把 MaaEnd 投递到那个会话里。
        $currentSession = [Diagnostics.Process]::GetCurrentProcess().SessionId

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
                $started = Get-Process -Name $exeProcess -ErrorAction SilentlyContinue |
                    Where-Object { $_.SessionId -eq $sessionId -and $_.Path -eq $exe } |
                    Select-Object -First 1
                if ($started) {
                    # 主程序从 stdout 读取这个 PID 来监控子会话里的 MaaEnd
                    [Console]::Out.WriteLine($started.Id)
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
