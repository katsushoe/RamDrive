param([switch]$Initialize, [string]$Msi)
$ErrorActionPreference = 'Stop'
$name = 'Akatsukisoft.RamDrive.Update.v1'
$public = Join-Path $PSScriptRoot 'src/update-public.txt'
if ($Initialize -and !(Test-Path -LiteralPath $public) -and ![Security.Cryptography.CngKey]::Exists($name)) {
    $options = [Security.Cryptography.CngKeyCreationParameters]::new()
    $options.KeyUsage = [Security.Cryptography.CngKeyUsages]::Signing
    $options.ExportPolicy = [Security.Cryptography.CngExportPolicies]::None
    $options.Parameters.Add([Security.Cryptography.CngProperty]::new('Length',[BitConverter]::GetBytes(3072),0))
    [Security.Cryptography.CngKey]::Create([Security.Cryptography.CngAlgorithm]::Rsa,$name,$options).Dispose()
}
$key = [Security.Cryptography.CngKey]::Open($name)
try {
    $blob = [Convert]::ToBase64String($key.Export([Security.Cryptography.CngKeyBlobFormat]::GenericPublicBlob))
    if ($Initialize -and !(Test-Path -LiteralPath $public)) {
        [IO.File]::WriteAllText($public,$blob)
    }
    if ([IO.File]::ReadAllText($public).Trim() -cne $blob) { throw 'Unexpected update key' }
    if ($Msi) {
        $path = (Resolve-Path -LiteralPath $Msi).Path
        $rsa = [Security.Cryptography.RSACng]::new($key)
        try {
            $signature = $rsa.SignData([IO.File]::ReadAllBytes($path),[Security.Cryptography.HashAlgorithmName]::SHA256,[Security.Cryptography.RSASignaturePadding]::Pkcs1)
            [IO.File]::WriteAllBytes("$path.sig",$signature)
        } finally { $rsa.Dispose() }
    }
} finally { $key.Dispose() }
