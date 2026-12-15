# Register the current user's Open with choices without overriding defaults.
[CmdletBinding()]
param([switch]$Remove)
$ErrorActionPreference = 'Stop'
$base = 'HKCU:\Software'
$classes = "$base\Classes"
$app = "$base\TorrentNG\Capabilities"
$registered = "$base\RegisteredApplications"
$openWith = "$classes\.torrent\OpenWithProgids"
if ($Remove) {
    Remove-ItemProperty $registered -Name 'TorrentNG' -ErrorAction SilentlyContinue
    Remove-ItemProperty $openWith -Name 'TorrentNG.File' -ErrorAction SilentlyContinue
    foreach ($key in @("$classes\TorrentNG.File", "$classes\TorrentNG.Magnet", $app)) {
        if (Test-Path -LiteralPath $key) { Remove-Item -LiteralPath $key -Recurse }
    }
    return
}
$exe = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot 'TorrentNG.exe')).ProviderPath
function Set-TorrentNGValue([string]$Key, [string]$Name, [string]$Value) {
    if (!(Test-Path -LiteralPath $Key)) { New-Item -Path $Key -Force | Out-Null }
    if ($Name) {
        New-ItemProperty -LiteralPath $Key -Name $Name -Value $Value -PropertyType String -Force | Out-Null
    } else {
        Set-Item -LiteralPath $Key -Value $Value
    }
}
foreach ($id in @('TorrentNG.File', 'TorrentNG.Magnet')) {
    Set-TorrentNGValue "$classes\$id" '' 'TorrentNG'
    Set-TorrentNGValue "$classes\$id\DefaultIcon" '' ('"{0}",0' -f $exe)
    Set-TorrentNGValue "$classes\$id\shell\open\command" '' ('"{0}" "%1"' -f $exe)
}
Set-TorrentNGValue "$classes\TorrentNG.Magnet" 'URL Protocol' ''
Set-TorrentNGValue $openWith 'TorrentNG.File' ''
Set-TorrentNGValue $app 'ApplicationName' 'TorrentNG'
Set-TorrentNGValue $app 'ApplicationDescription' 'Review torrent files and magnet links in TorrentNG.'
Set-TorrentNGValue "$app\FileAssociations" '.torrent' 'TorrentNG.File'
Set-TorrentNGValue "$app\URLAssociations" 'magnet' 'TorrentNG.Magnet'
Set-TorrentNGValue $registered 'TorrentNG' 'Software\TorrentNG\Capabilities'
Write-Output 'Choose TorrentNG for .torrent or MAGNET in Settings > Apps > Default apps.'
