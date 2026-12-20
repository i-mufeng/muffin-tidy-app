#requires -Version 7.2
# Local-only contract fixtures. Use a synthetic HEIC color chart, never a real photo.
# Requires FFmpeg with libx264. The output directory must not already exist.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [Parameter(Mandatory)][string]$SyntheticHeic
)
$ErrorActionPreference = 'Stop'
$null = Get-Command ffmpeg -CommandType Application
$heic = Get-Item -LiteralPath $SyntheticHeic
if ($heic.PSIsContainer -or $heic.Extension -ne '.heic') { throw 'Supply a synthetic .heic image' }
$dir = (New-Item -Path $OutputDirectory -ItemType Directory).FullName
$selected = (New-Item -Path (Join-Path $dir 'selected') -ItemType Directory).FullName
$collision = (New-Item -Path (Join-Path $dir 'collision') -ItemType Directory).FullName
$cid = [Guid]::NewGuid().ToString().ToUpperInvariant()

function New-EmbeddedJpeg {
    param(
        [Parameter(Mandatory)] [string] $OutputDirectory,
        [switch] $Legacy,
        [ValidateRange(1,60)] [int] $FrameRate = 8
    )
    $ErrorActionPreference = 'Stop'
    $base = [IO.Directory]::CreateDirectory($OutputDirectory).FullName
    $photo = Join-Path $base 'still.jpg'
    $video = Join-Path $base 'movie.mp4'
    $result = Join-Path $base 'PXL_20240111_123456789.MP.jpg'
    $pattern = "testsrc2=size=320x240:rate=$FrameRate"
    & ffmpeg -hide_banner -loglevel error -f lavfi -i $pattern -frames:v 1 -update 1 -n $photo
    if ($LASTEXITCODE -ne 0) {throw 'Cannot create synthetic JPEG'}
    & ffmpeg -hide_banner -loglevel error -f lavfi -i $pattern -t 1 -c:v libx264 -pix_fmt yuv420p -n $video
    if ($LASTEXITCODE -ne 0) {throw 'Cannot create synthetic MP4'}
    $length = (Get-Item -LiteralPath $video).Length
    if ($Legacy) {
        $camera = @"
GCamera:MicroVideo="1" GCamera:MicroVideoVersion="1" GCamera:MicroVideoOffset="$length" GCamera:MicroVideoPresentationTimestampUs="500000"/>
"@
    } else {
        $camera = @"
GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1" GCamera:MotionPhotoPresentationTimestampUs="500000">
<Container:Directory><rdf:Seq>
<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="0"/></rdf:li>
<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="$length"/></rdf:li>
</rdf:Seq></Container:Directory></rdf:Description>
"@
    }
    $xml = @"
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" $camera
</rdf:RDF></x:xmpmeta>
"@
    $payload = [Text.Encoding]::UTF8.GetBytes("http://ns.adobe.com/xap/1.0/`0" + $xml)
    $size = $payload.Length + 2
    $still = [IO.File]::ReadAllBytes($photo)
    $stream = [IO.File]::Open($result, [IO.FileMode]::CreateNew)
    try {
        $stream.Write([byte[]]@(0xff,0xd8,0xff,0xe1,($size -shr 8),($size -band 255)))
        $stream.Write($payload)
        $stream.Write($still, 2, ($still.Length - 2))
        $stream.Write([IO.File]::ReadAllBytes($video))
    } finally {
        $stream.Dispose()
    }
}

function New-SyntheticPair([string]$Name, [int]$Width, [string]$Extension, [string]$Identifier) {
    $image = Join-Path $selected "$Name.jpg"
    $video = Join-Path $selected "$Name.$Extension"
    $pattern = "testsrc2=size=${Width}x160:rate=8"
    if ($Name -eq 'heic') {
        Copy-Item -LiteralPath $heic.FullName -Destination (Join-Path $selected 'heic.heic')
    } else {
        ffmpeg -hide_banner -loglevel error -f lavfi -i $pattern -frames:v 1 -update 1 -n $image
        if ($LASTEXITCODE) { throw 'Cannot generate JPEG' }
    }
    $metadata = @()
    if ($Identifier) {
        $metadata = @('-movflags', 'use_metadata_tags', '-metadata', "com.apple.quicktime.content.identifier=$Identifier")
        $xml = @"
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:apple-fi="http://ns.apple.com/faceinfo/1.0/" apple-fi:Identifier="$Identifier"/></rdf:RDF></x:xmpmeta>
"@
        $payload = [Text.Encoding]::UTF8.GetBytes("http://ns.adobe.com/xap/1.0/`0" + $xml)
        $size = $payload.Length + 2
        $bytes = [IO.File]::ReadAllBytes($image)
        $prefix = [byte[]]@(0xff, 0xd8, 0xff, 0xe1, ($size -shr 8), ($size -band 255))
        [IO.File]::WriteAllBytes($image, $prefix + $payload + $bytes[2..($bytes.Length-1)])
    }
    ffmpeg -hide_banner -loglevel error -f lavfi -i $pattern -t 1 -c:v libx264 -pix_fmt yuv420p @metadata -n $video
    if ($LASTEXITCODE) { throw 'Cannot generate paired video' }
}

New-SyntheticPair 'paired' 232 'mov'
New-SyntheticPair 'heic' 242 'mov'
New-SyntheticPair 'huawei' 244 'mp4'
New-SyntheticPair 'apple' 246 'mov' $cid
foreach ($rate in 13, 14) {
    $sub = Join-Path $dir $rate.ToString()
    New-EmbeddedJpeg -OutputDirectory $sub -FrameRate $rate -Legacy:($rate -eq 14)
    Copy-Item -LiteralPath (Join-Path $sub 'PXL_20240111_123456789.MP.jpg') -Destination (Join-Path $selected "$rate.jpg")
}

# Same ID as apple.mov, distinct content. The collision case reuses these exact bytes.
$old = Join-Path $dir 'standalone.mov'
ffmpeg -hide_banner -loglevel error -f lavfi -i testsrc2=size=250x160:rate=8 -t 1 -c:v libx264 -pix_fmt yuv420p -movflags use_metadata_tags -metadata "com.apple.quicktime.content.identifier=$cid" -n $old
if ($LASTEXITCODE) { throw 'Cannot generate baseline video' }
Copy-Item -LiteralPath $old -Destination (Join-Path $collision 'other.mov')
ffmpeg -hide_banner -loglevel error -f lavfi -i testsrc2=size=252x160:rate=8 -frames:v 1 -update 1 -n (Join-Path $collision 'other.jpg')
if ($LASTEXITCODE) { throw 'Cannot generate conflict image' }
Write-Output $dir
