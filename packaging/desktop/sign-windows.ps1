# Runs only in the disposable Windows release job.
$ErrorActionPreference = 'Stop'
$wanted = $env:TNG_WINDOWS_CERT_SHA1
if ($wanted -notmatch '^[0-9a-fA-F]{40}$') { throw 'Set a signing certificate thumbprint' }
if (Test-Path "Cert:\CurrentUser\My\$wanted") { throw 'Refusing to replace an existing certificate' }
$path = Join-Path $env:RUNNER_TEMP "$([guid]::NewGuid()).pfx"
$certificates = @()
try {
    [IO.File]::WriteAllBytes($path, [Convert]::FromBase64String($env:TNG_WINDOWS_PFX_BASE64))
    $password = ConvertTo-SecureString $env:TNG_WINDOWS_PFX_PASSWORD -AsPlainText -Force
    Remove-Item Env:TNG_WINDOWS_PFX_BASE64, Env:TNG_WINDOWS_PFX_PASSWORD
    $certificates = @(Import-PfxCertificate -FilePath $path -CertStoreLocation Cert:\CurrentUser\My -Password $password)
    $signer = $certificates | Where-Object { $_.Thumbprint -eq $wanted -and $_.HasPrivateKey }
    if (-not $signer) { throw 'Signing certificate mismatch' }
    $binary = "crates/torrentng-desktop/target/$env:BUNDLE_TARGET/release/$env:DESKTOP_BIN"
    & bash packaging/desktop/package.sh windows $env:BUNDLE_SUFFIX $env:RELEASE_TAG $binary "engine/$env:ENGINE_BIN" dist
    if ($LASTEXITCODE) { throw 'Packaging or Authenticode verification failed' }
} finally {
    Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
    foreach ($cert in $certificates) {
        if ($cert.HasPrivateKey) { Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)" -DeleteKey -Force }
    }
}
