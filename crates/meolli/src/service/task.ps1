# Passed as a fixed command. Paths are data, including spaces and shell metacharacters.
$ErrorActionPreference = 'Stop'
$scheduler = New-Object -ComObject Schedule.Service
$scheduler.Connect()
$folder = $scheduler.GetFolder('\')
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$name = "meolli-$sid"
$marker = 'Managed by meolli discord setup.'
$task = $null
try {
    $task = $folder.GetTask($name)
} catch {
    if ($_.Exception.HResult -ne -2147024894) { throw } # ERROR_FILE_NOT_FOUND
}
if ($task -and $task.Definition.RegistrationInfo.Source -ne $marker) {
    throw 'the existing task was not written by meolli'
}
$running = $task -and $task.State -in 2, 4
switch ($env:MEOLLI_OPERATION) {
    'check' {}
    'stop' {
        if ($running) { $task.Stop(0) }
    }
    'start' {
        if (!$running) { $null = $task.Run($null) }
    }
    'install' {
        $definition = $scheduler.NewTask(0)
        $definition.RegistrationInfo.Source = $marker
        $definition.Principal.UserId = $sid
        $definition.Principal.RunLevel = 0 # least privilege
        $definition.Principal.LogonType = 3 # interactive token
        $trigger = $definition.Triggers.Create(9) # logon
        $trigger.UserId = $sid
        $action = $definition.Actions.Create(0) # exec
        $action.Path = $env:MEOLLI_LAUNCHER
        $action.WorkingDirectory = $env:MEOLLI_DIRECTORY
        $definition.Settings.MultipleInstances = 2 # ignore new
        $definition.Settings.ExecutionTimeLimit = 'PT0S'
        $definition.Settings.Priority = 5 # normal, where the default runs below other programs
        $definition.Settings.DisallowStartIfOnBatteries = $false
        $definition.Settings.StopIfGoingOnBatteries = $false
        $flags = if ($task) { 4 } else { 2 } # update or create, never overwrite an unexpected task
        $null = $folder.RegisterTaskDefinition($name, $definition, $flags, $sid, $null, 3)
    }
    default { throw 'unknown Task Scheduler operation' }
}
if ($running) { 'running' }
