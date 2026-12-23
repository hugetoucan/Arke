# Package a previously signed Arke+ build, without rebuilding it.
#Requires -Version 7.0
param([Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version)
$ErrorActionPreference = 'Stop'
Push-Location "$PSScriptRoot/.."
try {
    $metadata = (Get-Item -LiteralPath "dist/arke-$Version.exe").VersionInfo
    if ($metadata.ProductName -ne 'Arke+' -or $metadata.ProductVersion -ne $Version) {
        throw 'Arke+ version metadata mismatch'
    }
    foreach ($asset in @("arke-$Version.exe", "arke-$Version-notes.md")) {
        $expected = (Get-Content "dist/$asset.sha256" -Raw).Split(' ')[0]
        if ((Get-FileHash "dist/$asset").Hash -ne $expected) { throw "Checksum mismatch for $asset" }
    }
    # Archive only the signed payload, marker and public documentation. Never
    # package a running copy's profile or staging directory.
    $archive = Join-Path $PWD "dist/Arke-Plus-$Version-windows-x64.zip"
    $staging = "$archive.$([guid]::NewGuid()).tmp"
    $zip = [IO.Compression.ZipFile]::Open($staging, 'Create')
    try {
        $entries = [ordered]@{
            "dist/arke-$Version.exe" = 'arke.exe'
            "dist/arke-$Version.exe.minisig" = 'arke.exe.minisig'
            "dist/arke-$Version-notes.md" = 'README.md'
            "dist/arke-$Version-notes.md.minisig" = 'README.md.minisig'
            'LICENSE' = 'LICENSE'
            'THIRD_PARTY_NOTICES.md' = 'THIRD_PARTY_NOTICES.md'
            'THIRD_PARTY_LICENSES.md' = 'THIRD_PARTY_LICENSES.md'
            'docs/arke-plus-licenses.md' = 'arke-plus-licenses.md'
            'docs/arke-plus.ru.md' = 'README.ru.md'
        }
        foreach ($file in $entries.Keys) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip, (Resolve-Path -LiteralPath $file).Path, $entries[$file])
        }
        [void]$zip.CreateEntry('portable')
    } finally {
        $zip.Dispose()
    }
    [IO.File]::Move($staging, $archive, $true)
    $digest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$archive.sha256" -Encoding ascii -Value "$digest  $([IO.Path]::GetFileName($archive))"
} finally {
    Pop-Location
}
