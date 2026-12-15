param(
    [Parameter(Mandatory)] [string]$ReleaseTag,
    [Parameter(Mandatory)] [string]$OutputDirectory
)

$ErrorActionPreference = 'Stop'
$repository = 'snapetech-org/TorrentNG'
$packageId = 'torrentng'
if ($ReleaseTag -notmatch '^(?:main-|v)([0-9]{8})-([1-9][0-9]*)$') {
    throw 'TorrentNG requires a stable main-YYYYMMDD-N or vYYYYMMDD-N release tag.'
}
$version = "$($Matches[1]).$($Matches[2]).0"
$assetName = "torrentng-desktop-$ReleaseTag-windows-x86_64.zip"
$checksumAsset = "SHA256SUMS-$ReleaseTag.txt"

git merge-base --is-ancestor "refs/tags/$ReleaseTag" refs/remotes/origin/main
if ($LASTEXITCODE -ne 0) { throw "$ReleaseTag must point to a commit on main." }

$releaseJson = gh api "repos/$repository/releases/tags/$ReleaseTag"
if ($LASTEXITCODE -ne 0) { throw "Could not load GitHub release $ReleaseTag." }
$release = $releaseJson | ConvertFrom-Json
if ($release.tag_name -cne $ReleaseTag -or $release.draft -or $release.prerelease -or -not $release.published_at) {
    throw 'Chocolatey packaging requires the exact published stable release.'
}
$assets = @($release.assets | Where-Object { $_.name -ceq $assetName -and $_.state -eq 'uploaded' })
if ($assets.Count -ne 1 -or $assets[0].size -le 0 -or $assets[0].size -gt 190000000) {
    throw "Expected exactly one $assetName within the 190000000-byte payload budget."
}
$assetUrl = "https://github.com/$repository/releases/download/$ReleaseTag/$assetName"
$digest = [regex]::Match([string]$assets[0].digest, '^sha256:([0-9a-f]{64})$')
if ($assets[0].browser_download_url -ne $assetUrl -or -not $digest.Success) {
    throw "Missing official download URL or SHA-256 digest for $assetName."
}
$checksum = $digest.Groups[1].Value
if ($checksum -match '^0{64}$') { throw "Invalid SHA-256 digest for $assetName." }
$sums = gh release download $ReleaseTag --repo $repository --pattern $checksumAsset --output -
if ($LASTEXITCODE -ne 0) { throw "Failed to download $checksumAsset." }
$checksumPattern = '^(?<hash>[0-9a-fA-F]{64})\s+\*?' + [regex]::Escape($assetName) + '\s*$'
$checks = @($sums | Select-String -Pattern $checksumPattern)
if ($checks.Count -ne 1 -or $checks[0].Matches[0].Groups['hash'].Value -ne $checksum) {
    throw "The published checksum and GitHub digest disagree for $assetName."
}

$stage = Join-Path $OutputDirectory 'stage'
$tools = Join-Path $stage 'tools'
New-Item -ItemType Directory -Path $tools -Force | Out-Null
$notesUrl = "https://github.com/$repository/releases/tag/$ReleaseTag"
$nuspec = Join-Path $stage "$packageId.nuspec"
$template = Get-Content -LiteralPath (Join-Path $PSScriptRoot "$packageId.nuspec.in") -Raw
Set-Content -LiteralPath $nuspec -Value ($template.Replace('__PACKAGE_VERSION__', $version).Replace('__RELEASE_NOTES__', $notesUrl)) -Encoding utf8NoBOM
$installer = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'tools/chocolateyinstall.ps1.in') -Raw
Set-Content -LiteralPath (Join-Path $tools 'chocolateyinstall.ps1') -Value ($installer.Replace('__ASSET_URL__', $assetUrl).Replace('__ASSET_SHA256__', $checksum)) -Encoding utf8NoBOM

choco pack $nuspec --outputdirectory $OutputDirectory
if ($LASTEXITCODE -ne 0) { throw "Chocolatey failed to pack $packageId." }
$packageFile = Join-Path $OutputDirectory "$packageId.$version.nupkg"
$zip = [IO.Compression.ZipFile]::OpenRead($packageFile)
try {
    $reader = [IO.StreamReader]::new($zip.GetEntry("$packageId.nuspec").Open())
    try { [xml]$packed = $reader.ReadToEnd() } finally { $reader.Dispose() }
    $reader = [IO.StreamReader]::new($zip.GetEntry('tools/chocolateyinstall.ps1').Open())
    try { $install = $reader.ReadToEnd() } finally { $reader.Dispose() }
} finally {
    $zip.Dispose()
}
$metadata = $packed.package.metadata
if ($metadata.id -ne $packageId -or $metadata.version -ne $version -or
    $metadata.releaseNotes -ne $notesUrl -or $metadata.iconUrl -notlike 'https://cdn.jsdelivr.net/*' -or
    $metadata.projectSourceUrl -ne "$($metadata.projectUrl)/tree/main" -or
    -not $install.Contains($assetUrl) -or -not $install.Contains($checksum)) {
    throw 'The packed Chocolatey metadata and installer must match the release.'
}

choco install $packageId --version $version --source $OutputDirectory --yes --no-progress
if ($LASTEXITCODE -ne 0) { throw "Chocolatey failed to install $packageId." }
$toolsDir = Join-Path $env:ChocolateyInstall 'lib/torrentng/tools'
$desktop = Join-Path $toolsDir 'TorrentNG.exe'
$daemon = Join-Path $toolsDir 'torrentngd.exe'
$shim = Join-Path $env:ChocolateyInstall 'bin/TorrentNG.exe'
if (-not (Test-Path -LiteralPath $desktop -PathType Leaf) -or -not (Test-Path -LiteralPath $shim -PathType Leaf)) {
    throw 'Chocolatey did not install the TorrentNG desktop executable and shim.'
}
& $daemon --version
if ($LASTEXITCODE -ne 0) { throw 'The bundled TorrentNG engine could not start.' }

choco uninstall $packageId --yes --no-progress
if ($LASTEXITCODE -ne 0) { throw "Chocolatey failed to uninstall $packageId." }
if ((Test-Path -LiteralPath $desktop) -or (Test-Path -LiteralPath $shim)) {
    throw 'Chocolatey did not uninstall the TorrentNG desktop executable and shim.'
}
