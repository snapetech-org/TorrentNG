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
        if ($signature.Status -ne 'Valid' -or -not $signature.TimeStamperCertificate -or $signature.SignerCertificate.Thumbprint -ne $env:TNG_WINDOWS_CERT_SHA1) {
            throw 'Unexpected package publisher'
        }
    }
}
function Test-TorrentNGPractice([string] $Directory) {
    $app = Join-Path $Directory 'TorrentNG.exe'
    Test-TorrentNGSignature $app
    Test-TorrentNGSignature (Join-Path $Directory 'torrentngd.exe')
    $result = Start-Process -FilePath $app -ArgumentList '--practice' -Wait -PassThru
    if ($result.ExitCode -ne 0) { throw 'Packaged practice download failed' }
}
$archives = @(Get-ChildItem -Path dist -Filter '*-windows-x86_64.zip')
if ($archives.Count -ne 1) { throw 'Missing portable Windows archive' }
$portable = Join-Path $env:RUNNER_TEMP ([System.Guid]::NewGuid().ToString())
Expand-Archive -LiteralPath $archives[0].FullName -DestinationPath $portable
Test-TorrentNGPractice $portable
Test-TorrentNGSignature $files[0].FullName
$initial = $files[0]
if ($env:TNG_PRIOR_DIST) {
    $previous = @(Get-ChildItem -Path $env:TNG_PRIOR_DIST -Filter '*-install.exe')
    if ($previous.Count -ne 1) { throw 'Expected exactly one previous installer' }
    $initial = $previous[0]
    Test-TorrentNGSignature $initial.FullName
}
Invoke-TorrentNGInstaller $initial.FullName @('/S')
Test-TorrentNGPractice $root
$originalVersion = (Get-ItemProperty -LiteralPath $key).DisplayVersion
$sentinel = Join-Path $root 'preserve.user'
Set-Content -LiteralPath $sentinel -Value 'user data'
Invoke-TorrentNGInstaller $files[0].FullName @('/S')
foreach ($file in @('TorrentNG.exe','torrentngd.exe','Uninstall.exe','Register-TorrentNG.ps1')) {
    $path = Join-Path $root $file
    if (-not (Test-Path -LiteralPath $path)) { throw "Missing $file" }
    Test-TorrentNGSignature $path
}
Test-TorrentNGPractice $root
if (-not (Test-Path $key)) { throw 'Missing uninstall registration' }
& (Join-Path $root 'torrentngd.exe') --version
if ($LASTEXITCODE) { throw 'Installed daemon failed' }
if ($env:TNG_PRIOR_DIST) {
    if ((Get-ItemProperty -LiteralPath $key).DisplayVersion -eq $originalVersion) { throw 'Upgrade version unchanged' }
    if ((Get-Content -LiteralPath $sentinel) -ne 'user data') { throw 'Upgrade removed user data' }
    Invoke-TorrentNGInstaller $initial.FullName @('/S')
    if ((Get-ItemProperty -LiteralPath $key).DisplayVersion -ne $originalVersion) { throw 'Rollback failed' }
    Test-TorrentNGPractice $root
}
Invoke-TorrentNGInstaller (Join-Path $root 'Uninstall.exe') @('/S')
# NSIS can relaunch the uninstaller from its temporary directory.
for ($attempt = 0; $attempt -lt 100 -and ((Test-Path $key) -or (Test-Path (Join-Path $root 'TorrentNG.exe'))); $attempt++) {
    Start-Sleep -Milliseconds 200
}
if ((Test-Path $key) -or (Test-Path (Join-Path $root 'TorrentNG.exe')) -or
    (Get-Content -LiteralPath $sentinel) -ne 'user data') { throw 'Uninstall validation failed' }
