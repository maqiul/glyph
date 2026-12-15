param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$TargetTriple = "x86_64-pc-windows-msvc",
    [string]$BinaryPath
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if ($BinaryPath) {
    $binary = (Resolve-Path $BinaryPath).Path
} else {
    $binary = Join-Path $root "target/$TargetTriple/release/glyph-gpui.exe"
    if (-not (Test-Path $binary)) {
        $binary = Join-Path $root "target/release/glyph-gpui.exe"
    }
}
$tempRoot = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [System.IO.Path]::GetTempPath() }
$stage = Join-Path $tempRoot "glyph-package/Glyph"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Path $stage | Out-Null
Copy-Item $binary (Join-Path $stage "glyph-gpui.exe")
Copy-Item (Join-Path $root "assets/icons/icon.ico") (Join-Path $stage "glyph.ico")
$archive = Join-Path $root "target/glyph-v$Version-$TargetTriple.zip"
if (Test-Path $archive) { Remove-Item -Force $archive }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $archive
$hash = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLowerInvariant()
$archiveName = Split-Path -Leaf $archive
Set-Content -Path "$archive.sha256" -Value "$hash  $archiveName" -Encoding ascii
$makensis = Get-Command makensis -ErrorAction SilentlyContinue
if ($null -ne $makensis) {
  $installer = Join-Path $root "target/glyph-v$Version-$TargetTriple-setup.exe"
  & $makensis.Source "/DBINARY=$binary" "/DICON=$(Join-Path $stage 'glyph.ico')" "/DOUTPUT=$installer" (Join-Path $root "scripts/glyph.nsi")
  $installerHash = (Get-FileHash -Algorithm SHA256 $installer).Hash.ToLowerInvariant()
  $installerName = Split-Path -Leaf $installer
  Set-Content -Path "$installer.sha256" -Value "$installerHash  $installerName" -Encoding ascii
  Write-Output $installer
  Write-Output "$installer.sha256"
} elseif ($env:CI -eq "true") {
  throw "makensis is required in CI to build the Glyph installer"
} else {
  Write-Warning "makensis not found; portable ZIP built, installer skipped"
}
Write-Output $archive
Write-Output "$archive.sha256"
