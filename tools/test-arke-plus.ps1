#Requires -Version 7.0
# Run only against a trusted local build from arke-plus.ps1.
param([Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version)
$ErrorActionPreference = 'Stop'
$dist = Join-Path $PSScriptRoot '../dist'
$root = Join-Path ([IO.Path]::GetTempPath()) ('ArkePlus-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $root | Out-Null
$exe=Join-Path $root 'arke.exe'
$settings=Join-Path $root 'data/settings.json'
function Invoke-PlusApi([string]$json){
    $start=[Diagnostics.ProcessStartInfo]::new($exe)
    $start.UseShellExecute=$false
    $start.CreateNoWindow=$true
    $start.RedirectStandardOutput=$true
    $start.ArgumentList.Add('--api')
    $start.ArgumentList.Add($json)
    $child=[Diagnostics.Process]::Start($start)
    $read = $child.StandardOutput.ReadToEndAsync()
    if (!$child.WaitForExit(15000)) {
        $child.Kill()
        throw 'Arke+ API timeout'
    }
    $reply = $read.GetAwaiter().GetResult()
    if (!$reply){throw 'Empty reply'}
    $reply | ConvertFrom-Json
}
function Start-PlusCheck {
    $proc=Start-Process -FilePath $exe -ArgumentList ('"'+$root+'"') -WindowStyle Hidden -PassThru
    for ($n=0;$n -lt 24;$n++){
        Start-Sleep -Milliseconds 500
        $state=Invoke-PlusApi '{"v":1,"cmd":"state","selection":false}'
        if($state.windows.Count -gt 0 -and $state.windows[0].tabs.panes.location.path -contains $root){
            Start-Sleep -Seconds 1
            "Window ready, PID $($proc.Id)"
            return
        }
    }
    throw "Startup failed $($proc.Id) in $root"
}
function Stop-PlusCheck {
    Start-Process -FilePath $exe -ArgumentList '--quit' -WindowStyle Hidden -Wait
}
try {
    $archive=(Resolve-Path "$dist/Arke-Plus-$Version-windows-x64.zip").Path
    $expected=(Get-Content "$archive.sha256").Split(' ')[0]
    if((Get-FileHash $archive).Hash -ne $expected){throw 'ZIP hash mismatch'}
    [IO.Compression.ZipFile]::ExtractToDirectory($archive,$root)
    if((Get-FileHash $exe).Hash -ne (Get-FileHash "$dist/arke-$Version.exe").Hash){throw 'Archive mismatch'}
    $metadata=(Get-Item $exe).VersionInfo
    if($metadata.ProductName -ne 'Arke+' -or $metadata.ProductVersion -ne $Version){throw 'Wrong resource metadata'}
    $metadata | Select-Object ProductName,ProductVersion,FileDescription
    if (!(Test-Path "$root/README.ru.md") -or !(Test-Path "$root/portable") -or (Test-Path "$root/data")){throw 'Wrong portable archive layout'}
    $versionLine=& $exe --version | Out-String
    "CLI $versionLine"
    if($versionLine -notlike "arke $Version *"){throw 'Version not found'}
    New-Item -ItemType Directory -Path "$root/data" | Out-Null
    Set-Content -LiteralPath $settings -Encoding utf8 -Value '{"version":4,"onboarding_done":true,"show_hidden":false,"language":"ru","global_search":false,"tags":{"colors":{"Макет":12345},"items":{"\\\\test-server\\design\\test.psd":["\\\\test-server\\design\\test.psd",["Макет"]]}}}'
    Start-PlusCheck
    $response=Invoke-PlusApi '{"v":1,"cmd":"run","id":"toggle_hidden"}'
    if(!$response.ok){throw 'Could not change show_hidden'}
    Start-Sleep -Seconds 2
    Stop-PlusCheck
    $saved=(Get-Content $settings -Raw | ConvertFrom-Json).show_hidden
    if($saved -ne $true){throw "First save failed $root"}
    Start-PlusCheck
    $response=Invoke-PlusApi '{"v":1,"cmd":"run","id":"toggle_hidden"}'
    if(!$response.ok){throw 'Could not toggle after restart'}
    Start-Sleep -Seconds 2
    Stop-PlusCheck
    $again=(Get-Content $settings -Raw | ConvertFrom-Json).show_hidden
    $tags=(Get-Content $settings -Raw | ConvertFrom-Json).tags
    $path = '\\test-server\design\test.psd'
    if($tags.colors.'Макет' -ne 12345 -or $tags.items.$path[0] -ne $path -or $tags.items.$path[1][0] -ne 'Макет'){throw 'Tags did not survive two launches'}
    'Tag and UNC path preserved'
    if($again -ne $false){throw 'Second toggle did not persist'}
    "Profile after first/second run $saved / $again"
    'Portable profile check passed'
} finally {
    if(Get-Process arke -ErrorAction SilentlyContinue | Where-Object Path -eq $exe){Stop-PlusCheck}
    if ([IO.Path]::GetDirectoryName($root) -eq [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath()) -and
        [IO.Path]::GetFileName($root) -match '^ArkePlus-[a-zA-Z0-9._-]+$') {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}
