$ErrorActionPreference = 'Stop'
$service = New-Object -ComObject Schedule.Service
$service.Connect()
$folder = $service.GetFolder('\')
$dir = (Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\RamDrive' -ErrorAction SilentlyContinue).InstallDir
if (!$dir) { return }
$exe = Join-Path $dir 'ramdrive.exe'
$keys = foreach ($item in $folder.GetTasks(1)) {
    if ($item.Name -cnotmatch '^RamDrive-(Boot|Logon)-S-1-[0-9-]+\z') { continue }
    $source = 'RamDrive.' + $Matches[1] + '.v1'
    $def = $item.Definition
    if ($def.RegistrationInfo.Source -ceq $source -and $def.Actions.Count -eq 1 -and
        $def.Actions.Item(1).Type -eq 0 -and $def.Actions.Item(1).Path -eq $exe) {
        $item.Name
    }
}
foreach ($key in $keys) { $folder.DeleteTask($key,0) }
