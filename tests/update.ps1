param([string]$LegacyMsi)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$script = Get-Content (Join-Path $root 'src/update.ps1') -Raw
$functions = ($script -split '# Entry point')[0]
. ([scriptblock]::Create($functions))
# Exercise the same redirected stdin and stdout used by the tray, without msiexec.
foreach ($reply in 'GO','CANCEL','') {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.Arguments = '-NoProfile -NonInteractive -Command "' + $functions + 'if (Confirm-Update ''0.9.0'') { exit 10 } else { exit 11 }"'
    $child = [Diagnostics.Process]::Start($info)
    try {
        $line = $child.StandardOutput.ReadLineAsync()
        if (!$line.Wait(30000) -or $line.Result -cne 'READY 0.9.0') { throw 'Missing readiness response' }
        if ($reply) { $child.StandardInput.WriteLine($reply) }
        $child.StandardInput.Close()
        $expected = if ($reply -eq 'GO') { 10 } else { 11 }
        if (!$child.WaitForExit(30000) -or $child.ExitCode -ne $expected) { throw 'Invalid confirmation response' }
    } finally {
        if (!$child.HasExited) { $child.Kill() }
        $child.Dispose()
    }
}
'PASS approval, cancellation and pipe closure'
$env:RAMDRIVE_PUBLIC = Get-Content (Join-Path $root 'src/update-public.txt') -Raw
$version = ([xml](Get-Content (Join-Path $root 'installer.wxs') -Raw)).Wix.Package.Version
$msi = Join-Path $root "target/RamDrive-$version-x64.msi"
function Assert-Rejected($action, $reason) {
    try { & $action } catch { if ($_.Exception.Message -eq $reason) { return }; throw }
    throw "Expected rejection: $reason"
}
$release = @{draft=$false; prerelease=$false; tag_name='v1.10.2'}
if ((Get-StableVersion $release) -le [version]'1.9.99') { throw 'Version ordering' }
$release.draft = $true
Assert-Rejected { Get-StableVersion $release } Release
$release.draft = $false
$release.prerelease = $true
Assert-Rejected { Get-StableVersion $release } Release
$release.prerelease = $false
$release.tag_name = 'v1.10.2-rc'
Assert-Rejected { Get-StableVersion $release } Release
$temp = Join-Path $root ('target/'+[guid]::NewGuid().ToString())
$folder = Join-Path $temp 'updates'
[void][IO.Directory]::CreateDirectory($folder)
try {
    if ($LegacyMsi) {
        # Use a temporary key to test verification without signing an old release.
        $copy = Join-Path $folder ([IO.Path]::GetFileName($msi))
        Copy-Item -LiteralPath $LegacyMsi -Destination $copy
        $rsa = [Security.Cryptography.RSACng]::new(3072)
        try {
            $env:RAMDRIVE_PUBLIC = [Convert]::ToBase64String($rsa.Key.Export([Security.Cryptography.CngKeyBlobFormat]::GenericPublicBlob))
            [IO.File]::WriteAllBytes("$copy.sig",$rsa.SignData([IO.File]::ReadAllBytes($copy),[Security.Cryptography.HashAlgorithmName]::SHA256,[Security.Cryptography.RSASignaturePadding]::Pkcs1))
        } finally { $rsa.Dispose() }
        $msi = $copy
    } else {
        Copy-Item -LiteralPath $msi,"$msi.sig" -Destination $folder
    }
    $c = Get-Candidate $temp ([version]'0.0.1')
    Assert-Signature $c
    if ($LegacyMsi) { Assert-Rejected { Assert-Product $msi $c.Version } Product }
    else { Assert-Product $msi $c.Version }
    Assert-Rejected { Assert-Product $msi ([version]'9.9.9') } Product
    $c.Data[0] = $c.Data[0] -bxor 1
    Assert-Rejected { Assert-Signature $c } Signature
    $c.Data[0] = $c.Data[0] -bxor 1
    $c.Signature[0] = $c.Signature[0] -bxor 1
    Assert-Rejected { Assert-Signature $c } Signature
    'PASS release filtering, version ordering, signed MSI, product mismatch, modified MSI and signature'
    # A first installation has no LastUpdateAttempt value, even if the key exists.
    $env:RAMDRIVE_AUTO = '1'
    $env:RAMDRIVE_APP = Join-Path $temp 'ramdrive.exe'
    $env:RAMDRIVE_VERSION = '0.0.1'
    $env:RAMDRIVE_PID = $PID
    function Get-ItemPropertyValue($path,$name) {
        if ($name -eq 'InstallDir') { return $temp }
        throw 'Unexpected registry query'
    }
    function Get-ItemProperty { return @{LastUpdateAttempt=[DateTime]::UtcNow.AddMinutes(-1).Ticks} }
    if ((Invoke-Update) -ne 'WAIT') { throw 'Retry interval' }
    function Get-ItemProperty { return @{} }
    if ($LegacyMsi) {
        Assert-Rejected { Invoke-Update } Product
        function Assert-Product($path,$version) { if (![IO.File]::Exists($path)) { throw 'Missing staging file' } }
    }
    $script:confirmed = $false
    function Confirm-Update($v) { $script:confirmed = $true; return $false }
    Invoke-Update
    if (!$script:confirmed -or [IO.Directory]::GetFiles($temp).Count) { throw 'Cancelled update' }
    'PASS retry interval, cancellation and staging cleanup'
} finally {
    foreach ($file in $msi,"$msi.sig") { [IO.File]::Delete((Join-Path $folder ([IO.Path]::GetFileName($file)))) }
    [IO.Directory]::Delete($folder)
    [IO.Directory]::Delete($temp)
}
