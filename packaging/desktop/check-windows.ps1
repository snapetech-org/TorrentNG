# Run on a clean hosted Windows runner only. Keep all user-managed data.
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:LOCALAPPDATA 'Programs\TorrentNG'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\TorrentNG'
if ((Test-Path -LiteralPath $root) -or (Test-Path $key)) { throw 'An existing installation was found' }
$files = @(Get-ChildItem -Path dist -Filter '*-install.exe')
if ($files.Count -ne 1) { throw 'Missing Windows installer' }
function Invoke-TorrentNGInstaller([string] $Executable, [string[]] $Options) {
    $p = Start-Process -FilePath $Executable -ArgumentList $Options -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "Installer returned $($p.ExitCode)" }
}
function Test-TorrentNGSignature([string] $File) {
    if ($env:TNG_REQUIRE_SIGNING -eq '1') {
        $signature = Get-AuthenticodeSignature -LiteralPath $File
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $env:TNG_WINDOWS_CERT_SHA1) {
            throw 'Unexpected package publisher'
        }
    }
}
Test-TorrentNGSignature $files[0].FullName
Invoke-TorrentNGInstaller $files[0].FullName @('/S')
$sentinel = Join-Path $root 'preserve.user'
Set-Content -LiteralPath $sentinel -Value 'user data'
Invoke-TorrentNGInstaller $files[0].FullName @('/S')
foreach ($file in @('TorrentNG.exe','torrentngd.exe','Uninstall.exe','Register-TorrentNG.ps1')) {
    $path = Join-Path $root $file
    if (-not (Test-Path -LiteralPath $path)) { throw "Missing $file" }
    Test-TorrentNGSignature $path
}
if (-not (Test-Path $key)) { throw 'Missing uninstall registration' }
& (Join-Path $root 'torrentngd.exe') --version
if ($LASTEXITCODE) { throw 'Installed daemon failed' }
Invoke-TorrentNGInstaller (Join-Path $root 'Uninstall.exe') @('/S')
if ((Test-Path $key) -or (Test-Path (Join-Path $root 'TorrentNG.exe')) -or
    (Get-Content -LiteralPath $sentinel) -ne 'user data') { throw 'Uninstall validation failed' }
