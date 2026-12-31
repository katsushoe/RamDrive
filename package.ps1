$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
$PSNativeCommandUseErrorActionPreference = $true
$source = 'https://raw.githubusercontent.com/ArsenalRecon/Arsenal-Image-Mounter/29603aa2df6dde2d4c95d01751324afa623324ed'
[void][IO.Directory]::CreateDirectory("$PSScriptRoot\target")
function Expand-AimPackage($path, $name, $hash) {
    $zip = "target/$name.zip"
    if (!(Test-Path $zip)) {
        Invoke-WebRequest "$source/$path/$name.zip" -OutFile $zip -TimeoutSec 90
    }
    if ((Get-FileHash $zip).Hash -ne $hash) { throw "Unexpected archive: $name" }
    Expand-Archive $zip -DestinationPath target -Force
}
Expand-AimPackage 'Command%20line%20applications' 'aim_ll' 'FD133DDE40D92DCA74598729C7ED96F48800885204F86E57685253523C98A4DD'
Expand-AimPackage 'DriverSetup' 'DriverFiles' '48CAD74FCC343F0936894310A288093C0BC3153F2BB127A1DC1C414BDC266080'
if (!(Test-Path target/AIM-LICENSE.md)) {
    Invoke-WebRequest "$source/LICENSE.md" -OutFile target/AIM-LICENSE.md -TimeoutSec 45
}
foreach ($file in 'x64/aim_ll.exe','x64/aimapi.dll','Win10/phdskmnt.cat','CtlUnit/ctlunit.cat') {
    if ((Get-AuthenticodeSignature "target/$file").Status -ne 'Valid') { throw "Invalid signature: $file" }
}
$previousFlags = $env:RUSTFLAGS
try {
    # A clean Windows installation may not have the Visual C++ redistributable.
    $env:RUSTFLAGS = "$previousFlags -C target-feature=+crt-static".Trim()
    cargo rustc --locked --release --bin ramdrive -- -C link-arg=/MANIFEST:EMBED -C "link-arg=/MANIFESTUAC:level='requireAdministrator' uiAccess='false'"
    if ($LASTEXITCODE) { throw 'Build failed' }
    cargo build --locked --release --lib --features installer
    if ($LASTEXITCODE) { throw 'Driver setup build failed' }
} finally {
    $env:RUSTFLAGS = $previousFlags
}
$version = ([xml](Get-Content installer.wxs -Raw)).Wix.Package.Version
if (!(Select-String -Path Cargo.toml -SimpleMatch ('version = "' + $version + '"') -Quiet)) { throw 'Version mismatch' }
$msi = "target/RamDrive-$version-x64.msi"
if (Test-Path -LiteralPath "$msi.sig") { Remove-Item -LiteralPath "$msi.sig" }
wix build -arch x64 installer.wxs -o $msi
if ($LASTEXITCODE) { throw 'MSI failed' }
if ([Security.Cryptography.CngKey]::Exists('Akatsukisoft.RamDrive.Update.v1')) {
    ./sign-update.ps1 -Msi $msi
} else {
    Write-Warning 'No update signing key. Local installation only.'
}

