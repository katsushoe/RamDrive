$ErrorActionPreference = 'Stop'
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$installDir = Get-ItemPropertyValue -LiteralPath 'HKLM:\SOFTWARE\RamDrive' -Name InstallDir
$exe = Join-Path $installDir 'ramdrive.exe'
if ($env:RAMDRIVE_APP -ne $exe -or !(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Installation required' }
$name = 'RamDrive-Logon-' + $sid
$service = New-Object -ComObject Schedule.Service
$service.Connect()
$folder = $service.GetFolder('\')
$old = $null
try { $old = $folder.GetTask($name) } catch { if ($_.Exception.HResult -ne -2147024894) { throw } }
if ($old) {
    $def = $old.Definition
    $action = $def.Actions.Item(1)
    if ($def.RegistrationInfo.Source -ne 'RamDrive.Logon.v1' -or $def.Actions.Count -ne 1 -or $action.Path -ne $exe) { throw 'Task conflict' }
}
$value = $env:RAMDRIVE_SETTING
if ($env:RAMDRIVE_PREVIOUS) {
    if (!$old -or !$old.Enabled -or $action.Arguments -cne $env:RAMDRIVE_PREVIOUS) { throw 'Task changed' }
    if ($value -cnotmatch '^--logon [D-Z]:\|[0-9]{1,10}\|(NTFS|exFAT)\|[01]\|[01]$') { throw 'Invalid profile' }
    if ($value -cne $action.Arguments) {
        $action.Arguments = $value
        $null = $folder.RegisterTaskDefinition($name,$def,4,$sid,$null,3)
    }
    $folder.GetTask($name).Definition.Actions.Item(1).Arguments
} elseif ($value -eq 'read') {
    if ($old -and $old.Enabled) { $action.Arguments } else { 'off' }
} elseif ($value -eq 'off') {
    if ($old) { $folder.DeleteTask($name,0) }
    'off'
} else {
    if ($value -cnotmatch '^--logon( [D-Z]:\|[0-9]{1,10}\|(NTFS|exFAT)\|[01]\|[01])?$') { throw 'Invalid arguments' }
    $task = $service.NewTask(0)
    $task.RegistrationInfo.Source = 'RamDrive.Logon.v1'
    $task.RegistrationInfo.Description = 'RamDrive tray at user sign-in'
    $task.Principal.UserId = $sid
    $task.Principal.LogonType = 3
    $task.Principal.RunLevel = 1
    $task.Settings.ExecutionTimeLimit = 'PT0S'
    $task.Settings.DisallowStartIfOnBatteries = $false
    $task.Settings.StopIfGoingOnBatteries = $false
    $task.Settings.MultipleInstances = 2
    $trigger = $task.Triggers.Create(9)
    $trigger.UserId = $sid
    $trigger.Delay = 'PT10S'
    $action = $task.Actions.Create(0)
    $action.Path = $exe
    $action.WorkingDirectory = Split-Path $exe
    $action.Arguments = $value
    $saved = $folder.RegisterTaskDefinition($name,$task,6,$sid,$null,3)
    $saved.Definition.Actions.Item(1).Arguments
}
