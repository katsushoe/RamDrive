$ErrorActionPreference = 'Stop'
$pattern = '(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,4})'
function Get-Candidate($dir, [version]$current) {
    $inbox = Join-Path $dir 'updates'
    $best = $current
    if ([IO.Directory]::Exists($inbox)) {
        foreach ($file in [IO.Directory]::EnumerateFiles($inbox,'*.msi')) {
            if ([IO.Path]::GetFileName($file) -cmatch ('^RamDrive-(' + $pattern + ')-x64\.msi\z')) {
                $v = [version]$Matches[1]
                if ($v -gt $best) { $best = $v; $local = $file }
            }
        }
    }
    if ($local) {
        if ([IO.FileInfo]::new($local).Length -gt 16MB -or [IO.FileInfo]::new($local+'.sig').Length -ne 384) { throw 'Size' }
        return @{Version=$best; Data=[IO.File]::ReadAllBytes($local); Signature=[IO.File]::ReadAllBytes($local+'.sig')}
    }
    Add-Type -AssemblyName System.Net.Http
    $client = [Net.Http.HttpClient]::new()
    try {
        $client.Timeout = [TimeSpan]::FromSeconds(30)
        $client.MaxResponseContentBufferSize = 16MB
        $client.DefaultRequestHeaders.UserAgent.ParseAdd('RamDrive/'+$current)
        $repo = 'katsushoe/RamDrive'
        $response = $client.GetAsync('https://api.github.com/repos/'+$repo+'/releases/latest').GetAwaiter().GetResult()
        if ([int]$response.StatusCode -eq 404) { return 'UNAVAILABLE' }
        [void]$response.EnsureSuccessStatusCode()
        $release = $response.Content.ReadAsStringAsync().GetAwaiter().GetResult() | ConvertFrom-Json
        $version = Get-StableVersion $release
        if ($version -le $current) { return 'CURRENT' }
        $url = 'https://github.com/'+$repo+'/releases/download/'+$release.tag_name+'/RamDrive-'+$version+'-x64.msi'
        return @{Version=$version; Signature=$client.GetByteArrayAsync($url+'.sig').GetAwaiter().GetResult(); Data=$client.GetByteArrayAsync($url).GetAwaiter().GetResult()}
    } finally { $client.Dispose() }
}
function Get-StableVersion($release) {
    if ($release.draft -ne $false -or $release.prerelease -ne $false -or $release.tag_name -cnotmatch ('^v?('+$pattern+')\z')) { throw 'Release' }
    return [version]$Matches[1]
}
function Assert-Signature($candidate) {
    $key = [Security.Cryptography.CngKey]::Import([Convert]::FromBase64String($env:RAMDRIVE_PUBLIC),[Security.Cryptography.CngKeyBlobFormat]::GenericPublicBlob)
    try {
        $rsa = [Security.Cryptography.RSACng]::new($key)
        try {
            if (!$rsa.VerifyData($candidate.Data,$candidate.Signature,[Security.Cryptography.HashAlgorithmName]::SHA256,[Security.Cryptography.RSASignaturePadding]::Pkcs1)) { throw 'Signature' }
        } finally { $rsa.Dispose() }
    } finally { $key.Dispose() }
}
function Assert-Product($path, $version) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.OpenDatabase($path,0)
    $view = $db.OpenView('SELECT Property, Value FROM Property')
    $view.Execute()
    $fields = @{}
    while ($row = $view.Fetch()) { $fields[$row.StringData(1)] = $row.StringData(2) }
    $view.Close()
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($db)
    if ($fields.ProductName -cne 'RamDrive' -or $fields.Manufacturer -cne 'Akatsukisoft' -or
        $fields.UpgradeCode -ne '{39B8919D-30F6-422A-A92E-C66DA48FF3DB}' -or $fields.ProductVersion -cne $version.ToString()) { throw 'Product' }
}
function Confirm-Update($version) {
    [Console]::WriteLine('READY '+$version)
    [Console]::Out.Flush()
    return [Console]::ReadLine() -ceq 'GO'
}
function Invoke-Update {
    $dir = (Get-ItemPropertyValue 'HKLM:\SOFTWARE\RamDrive' InstallDir).TrimEnd('\')
    if ((Join-Path $dir 'ramdrive.exe') -ne $env:RAMDRIVE_APP) { throw 'Location' }
    $state = 'HKCU:\Software\RamDrive'
    $now = [DateTime]::UtcNow.Ticks
    $last = (Get-ItemProperty -LiteralPath $state -ErrorAction SilentlyContinue).LastUpdateAttempt
    if ($env:RAMDRIVE_AUTO -eq '1' -and $last -and $now -gt $last -and $now-$last -lt [TimeSpan]::FromDays(1).Ticks) { return 'WAIT' }
    $candidate = Get-Candidate $dir ([version]$env:RAMDRIVE_VERSION)
    if ($candidate -is [string]) { return $candidate }
    Assert-Signature $candidate
    $path = Join-Path $dir ([guid]::NewGuid().ToString()+'.msi')
    $stream = [IO.File]::Open($path,'CreateNew','Write','None')
    try {
        try { $stream.Write($candidate.Data,0,$candidate.Data.Length) } finally { $stream.Dispose() }
        Assert-Product $path $candidate.Version
        $parent = [Diagnostics.Process]::GetProcessById([int]$env:RAMDRIVE_PID)
        if (!(Confirm-Update $candidate.Version) -or !$parent.WaitForExit(30000)) { return }
        try {
            if (!(Test-Path $state)) { [void](New-Item $state -Force) }
            Set-ItemProperty $state LastUpdateAttempt $now -Type QWord
            $q = [char]34
            $arguments = '/i '+$q+$path+$q+' /qn /norestart INSTALLFOLDER='+$q+$dir+$q
            $proc = Start-Process (Join-Path ([Environment]::SystemDirectory) 'msiexec.exe') -ArgumentList $arguments -WindowStyle Hidden -PassThru -Wait
            Set-ItemProperty $state LastUpdateResult ($candidate.Version.ToString()+' MSI '+$proc.ExitCode)
        } finally {
            Start-Process -FilePath $env:RAMDRIVE_APP -WorkingDirectory $dir -WindowStyle Hidden
        }
    } finally { [IO.File]::Delete($path) }
}

# Entry point
Invoke-Update
