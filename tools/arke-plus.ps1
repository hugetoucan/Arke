# Build the Windows x64 portable channel locally. This command never publishes.
#Requires -Version 7.0
param(
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory)][string]$Notes,
    [switch]$DebugBuild
)
$ErrorActionPreference = 'Stop'
$notesFile = (Resolve-Path -LiteralPath $Notes).Path
Push-Location "$PSScriptRoot/.."
try {
    $env:ARKE_RELEASES_REPO = 'hugetoucan/Arke'
    $env:ARKE_CHANNEL = 'stable'
    $env:ARKE_VERSION = $Version
    $env:CARGO_PROFILE_DEV_DEBUG = '0'
    $toolchain = '+' + (Select-String '^channel = "([^"]+)"' rust-toolchain.toml).Matches.Groups[1].Value
    $options = @('build','--locked','--bin','arke')
    $profile = 'debug'
    if (!$DebugBuild) {
        $options += '--release'
        $profile = 'release'
    }
    cargo $toolchain @options
    if ($LASTEXITCODE) { throw 'Application build failed' }
    cargo $toolchain build --locked -p xtask
    if ($LASTEXITCODE) { throw 'Signing tool build failed' }
    New-Item -ItemType Directory -Force dist | Out-Null
    Copy-Item "target/$profile/arke.exe" "dist/arke-$Version.exe"
    Copy-Item -LiteralPath $notesFile -Destination "dist/arke-$Version-notes.md"
    $key = Get-Content -Raw -LiteralPath "$env:LOCALAPPDATA/ArkePlus/Signing/update-key.dpapi" | ConvertTo-SecureString
    $start = [Diagnostics.ProcessStartInfo]::new((Resolve-Path target/debug/xtask.exe).Path)
    $start.UseShellExecute = $false
    $start.Arguments = "sign-portable $Version"
    $start.Environment['MINISIGN_SECRET_KEY'] = ConvertFrom-SecureString $key -AsPlainText
    $child = [Diagnostics.Process]::Start($start)
    [void]$start.Environment.Remove('MINISIGN_SECRET_KEY')
    $child.WaitForExit()
    if ($child.ExitCode) { throw 'Signature verification failed' }
    & "$PSScriptRoot/package-arke-plus.ps1" -Version $Version
} finally {
    Pop-Location
}
