$ErrorActionPreference = 'Stop'
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$installDir = Get-ItemPropertyValue -LiteralPath 'HKLM:\SOFTWARE\RamDrive' -Name InstallDir
$exe = Join-Path $installDir 'ramdrive.exe'
if ($env:RAMDRIVE_APP -ne $exe -or !(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Installation required' }
$name = 'RamDrive-Logon-' + $sid
$bootName = 'RamDrive-Boot-' + $sid
$service = New-Object -ComObject Schedule.Service
$service.Connect()
$folder = $service.GetFolder('\')
$profilePattern = '[D-Z]:\|[0-9]{1,10}\|(NTFS|exFAT)\|[01]\|[01]'
function Get-OwnedTask($key,$source) {
    try { $item = $folder.GetTask($key) } catch {
        if ($_.Exception.HResult -eq -2147024894) { return }
        throw
    }
    $def = $item.Definition
    if ($def.RegistrationInfo.Source -ne $source -or $def.Actions.Count -ne 1 -or
        $def.Actions.Item(1).Type -ne 0 -or $def.Actions.Item(1).Path -ne $exe) { throw 'Task conflict' }
    return $item
}
function New-StartupTask($isBoot,$arguments) {
    $task = $service.NewTask(0)
    if ($isBoot) {
        $task.RegistrationInfo.Source = 'RamDrive.Boot.v1'
        $task.RegistrationInfo.Description = 'Create RAM disk at Windows startup'
        $task.Principal.UserId = 'S-1-5-18'
        $task.Principal.LogonType = 5
        $trigger = $task.Triggers.Create(8)
    } else {
        $task.RegistrationInfo.Source = 'RamDrive.Logon.v1'
        $task.RegistrationInfo.Description = 'RamDrive tray at user sign-in'
        $task.Principal.UserId = $sid
        $task.Principal.LogonType = 3
        $trigger = $task.Triggers.Create(9)
        $trigger.UserId = $sid
    }
    $task.Principal.RunLevel = 1
    $task.Settings.ExecutionTimeLimit = 'PT0S'
    $task.Settings.DisallowStartIfOnBatteries = $false
    $task.Settings.StopIfGoingOnBatteries = $false
    $task.Settings.MultipleInstances = 2
    $action = $task.Actions.Create(0)
    $action.Path = $exe
    $action.WorkingDirectory = Split-Path $exe
    $action.Arguments = $arguments
    return $task
}
function Set-StartupTask($key,$old,$def,$user,$type) {
    if ($def) {
        $mode = if ($old) { 4 } else { 2 }
        $null = $folder.RegisterTaskDefinition($key,$def,$mode,$user,$null,$type)
    } elseif ($old) { $folder.DeleteTask($key,0) }
}
function Read-Setting($tray,$disk) {
    if ($disk -and $disk.Enabled) {
        $arg = $disk.Definition.Actions.Item(1).Arguments
        if ($arg -cnotmatch ('^--boot ([a-f0-9]{32}) (' + $profilePattern + ')\z')) { throw 'Bad boot task' }
        $pair = $Matches[1]
        $config = $Matches[2]
        if (!$tray -or !$tray.Enabled -or $tray.Definition.Actions.Item(1).Arguments -cne ('--tray '+$pair)) { throw 'Task pair mismatch' }
        return '--logon '+$config
    }
    if (!$tray -or !$tray.Enabled) { return 'off' }
    $arg = $tray.Definition.Actions.Item(1).Arguments
    if ($arg -cmatch '^--tray [a-f0-9]{32}\z') { return '--logon' }
    return $arg
}
$old = Get-OwnedTask $name 'RamDrive.Logon.v1'
$boot = Get-OwnedTask $bootName 'RamDrive.Boot.v1'
$current = Read-Setting $old $boot
$value = $env:RAMDRIVE_SETTING
if ($value -eq 'read') { return $current }
if ($env:RAMDRIVE_PREVIOUS -and $current -cne $env:RAMDRIVE_PREVIOUS) { throw 'Task changed' }
if ($value -ne 'off' -and $value -cnotmatch ('^--logon( ' + $profilePattern + ')?\z')) { throw 'Invalid arguments' }
$trayTask = $null
$bootTask = $null
if ($value -ne 'off') {
    $trayArgs = '--logon'
    if ($value -cne '--logon') {
        $pair = [guid]::NewGuid().ToString('N')
        $bootTask = New-StartupTask $true ('--boot '+$pair+' '+$value.Substring(8))
        $trayArgs = '--tray '+$pair
    }
    $trayTask = New-StartupTask $false $trayArgs
}
$oldTray = if ($old) { $old.Definition }
$oldBoot = if ($boot) { $boot.Definition }
$bootChanged = $false
$trayChanged = $false
try {
    Set-StartupTask $bootName $boot $bootTask 'S-1-5-18' 5
    $bootChanged = $true
    Set-StartupTask $name $old $trayTask $sid 3
    $trayChanged = $true
    $saved = Read-Setting (Get-OwnedTask $name 'RamDrive.Logon.v1') (Get-OwnedTask $bootName 'RamDrive.Boot.v1')
    if ($saved -cne $value) { throw 'Registration mismatch' }
    $saved
} catch {
    try {
        if ($trayChanged) { Set-StartupTask $name $trayTask $oldTray $sid 3 }
    } finally {
        if ($bootChanged) { Set-StartupTask $bootName $bootTask $oldBoot 'S-1-5-18' 5 }
    }
    throw
}
