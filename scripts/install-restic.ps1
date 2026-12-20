# Optional helper for the Windows x64 portable build. Requires PowerShell 7.
# No PATH changes. Accept a previously downloaded official zip for offline use.
#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$AppDirectory,
    [string]$Archive
)
$ErrorActionPreference = 'Stop'
$folder = Get-Item -LiteralPath $AppDirectory
if (!$folder.PSIsContainer -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Select the directory containing the desktop application.'
}
$expectedZip = 'bba9061c3dce081701ab353ec8cb73a78be73b71a538aad560f2d1067602b7fe'
$expectedExe = '2683eb2b061f11568b9132ac0242f183ba4b3a0ed7630f1186a57e889c82a0e2'
$name = 'restic_0.20.0_windows_amd64'
$destination = Join-Path $folder.FullName 'restic.exe'
if (Test-Path -LiteralPath $destination) {
    if (((Get-Item -LiteralPath $destination).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-FileHash -LiteralPath $destination).Hash -ne $expectedExe) {
        throw 'Refusing to replace an existing restic.exe.'
    }
    Write-Output 'Restic is already verified.'
    return
}
$tmp = [IO.Path]::GetTempFileName()
$stage = Join-Path $folder.FullName ([guid]::NewGuid().ToString('N') + '.tmp')
try {
    if (!$Archive) {
        Invoke-WebRequest -Uri "https://github.com/restic/restic/releases/download/v0.20.0/$name.zip" -OutFile $tmp
        $Archive = $tmp
    }
    $zip = (Get-Item -LiteralPath $Archive).FullName
    if ((Get-FileHash -LiteralPath $zip).Hash -ne $expectedZip) { throw 'Unexpected Restic archive.' }
    $bundle = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entry = $bundle.GetEntry("$name.exe")
        if (!$entry) { throw 'Missing Restic executable.' }
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $stage, $false)
    } finally {
        $bundle.Dispose()
    }
    if ((Get-FileHash -LiteralPath $stage).Hash -ne $expectedExe) { throw 'Unexpected Restic binary.' }
    [IO.File]::Move($stage, $destination)
    Write-Output 'Verified and installed Restic 0.20.0.'
} finally {
    Remove-Item -LiteralPath $tmp -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage }
}
