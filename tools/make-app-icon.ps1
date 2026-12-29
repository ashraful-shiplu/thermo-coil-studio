# Draws the application icon: three inclined fins on a rounded accent square,
# the mark in the Studio toolbar (`app_mark` in studio/style.rs).
#
#     .\tools\make-app-icon.ps1
#
# Writes the multi-size icon of the program, installer and shortcuts, and the
# PNG of the window. Run it again only after changing the mark.

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$assets = Join-Path $PSScriptRoot '..\crates\thermocoil-ui\assets'
New-Item -ItemType Directory -Force -Path $assets | Out-Null
$assets = (Resolve-Path $assets).Path

function New-Mark([int]$size) {
    # Draw large and reduce, so small sizes stay smooth.
    $scale = 4
    $n = $size * $scale
    $unit = $n / 30.0
    $large = [Drawing.Bitmap]::new($n, $n, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($large)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $d = 2 * 6.5 * $unit
    $path = [Drawing.Drawing2D.GraphicsPath]::new()
    $path.AddArc(0, 0, $d, $d, 180, 90)
    $path.AddArc($n - $d, 0, $d, $d, 270, 90)
    $path.AddArc($n - $d, $n - $d, $d, $d, 0, 90)
    $path.AddArc(0, $n - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    $brush = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(255, 12, 122, 111))
    $g.FillPath($brush, $path)
    # A thin line would fade at the smallest sizes.
    $width = if ($size -le 20) { 3.2 } elseif ($size -le 32) { 2.8 } else { 2.4 }
    $pen = [Drawing.Pen]::new([Drawing.Color]::White, $width * $unit)
    $pen.StartCap = 'Round'
    $pen.EndCap = 'Round'
    foreach ($y in 9.0, 15.0, 21.0) {
        $g.DrawLine($pen, 7.5 * $unit, ($y + 2.5) * $unit, 22.5 * $unit, ($y - 2.5) * $unit)
    }
    $g.Dispose()
    $small = [Drawing.Bitmap]::new($size, $size, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($small)
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
    $g.CompositingMode = 'SourceCopy'
    $edge = [Drawing.Imaging.ImageAttributes]::new()
    $edge.SetWrapMode('TileFlipXY')
    $g.DrawImage($large, [Drawing.Rectangle]::new(0, 0, $size, $size), 0, 0, $n, $n, 'Pixel', $edge)
    $g.Dispose()
    $large.Dispose()
    $small
}

function Get-Png($bitmap) {
    $stream = [IO.MemoryStream]::new()
    $bitmap.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
    , $stream.ToArray()
}

# A 32-bit device-independent bitmap, bottom row first, with an empty mask.
function Get-Dib($bitmap) {
    $n = $bitmap.Width
    $stream = [IO.MemoryStream]::new()
    $w = [IO.BinaryWriter]::new($stream)
    $w.Write([int]40); $w.Write([int]$n); $w.Write([int](2 * $n))
    $w.Write([int16]1); $w.Write([int16]32)
    foreach ($zero in 1..6) { $w.Write([int]0) }
    for ($y = $n - 1; $y -ge 0; $y--) {
        for ($x = 0; $x -lt $n; $x++) { $w.Write([int]$bitmap.GetPixel($x, $y).ToArgb()) }
    }
    $w.Write([byte[]]::new([int]([math]::Ceiling($n / 32.0) * 4 * $n)))
    , $stream.ToArray()
}

$sizes = 16, 20, 24, 32, 40, 48, 64, 256
$images = foreach ($size in $sizes) {
    $bitmap = New-Mark $size
    $bytes = if ($size -eq 256) { Get-Png $bitmap } else { Get-Dib $bitmap }
    if ($size -eq 256) { [IO.File]::WriteAllBytes((Join-Path $assets 'thermocoil-studio.png'), $bytes) }
    [pscustomobject]@{ Size = $size; Bytes = $bytes }
}
$stream = [IO.MemoryStream]::new()
$w = [IO.BinaryWriter]::new($stream)
$w.Write([int16]0); $w.Write([int16]1); $w.Write([int16]$images.Count)
$offset = 6 + 16 * $images.Count
foreach ($image in $images) {
    $side = [byte]($image.Size % 256)
    $w.Write($side); $w.Write($side); $w.Write([int16]0)
    $w.Write([int16]1); $w.Write([int16]32)
    $w.Write([int]$image.Bytes.Length); $w.Write([int]$offset)
    $offset += $image.Bytes.Length
}
foreach ($image in $images) { $w.Write([byte[]]$image.Bytes) }
[IO.File]::WriteAllBytes((Join-Path $assets 'thermocoil-studio.ico'), $stream.ToArray())
Get-ChildItem $assets
