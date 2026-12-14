# Draws assets\cornisa.ico: a dark glass tile with the bar floating near its lower edge.
Add-Type -AssemblyName System.Drawing
$out = Join-Path $PSScriptRoot '..\assets\cornisa.ico'
function Round($x, $y, $w, $h, $r) {
    $p = New-Object System.Drawing.Drawing2D.GraphicsPath; $d = 2 * $r
    $p.AddArc($x, $y, $d, $d, 180, 90); $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90); $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure(); , $p
}
function Colour($a, $v) { [System.Drawing.Color]::FromArgb($a, $v, $v, [math]::Min(255, $v + 3)) }
function Fade($y, $h, $from, $to) {
    $r = New-Object System.Drawing.RectangleF 0, ($y - 1), 10, ($h + 2)
    New-Object System.Drawing.Drawing2D.LinearGradientBrush $r, $from, $to, 90
}
$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$images = foreach ($s in $sizes) {
    $b = New-Object System.Drawing.Bitmap $s, $s
    $g = [System.Drawing.Graphics]::FromImage($b); $g.SmoothingMode = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'
    $m = [math]::Max(0.5, $s * 0.035); $w = $s - 2 * $m
    $tile = Round $m $m $w $w ($w * 0.25)
    $g.FillPath((Fade $m $w (Colour 255 92) (Colour 255 24)), $tile)
    # Light on the upper rim, like the bar's glass.
    $g.DrawPath((New-Object System.Drawing.Pen (Fade $m $w (Colour 190 255) (Colour 30 255)), ([math]::Max(0.8, $s / 85))), $tile)
    $bw = $s * 0.68; $bh = [math]::Max(4, [math]::Round($s * 0.21)); $bx = ($s - $bw) / 2; $by = [math]::Round($s * 0.6)
    $g.FillPath((Fade $by $bh (Colour 255 255) (Colour 255 205)), (Round $bx $by $bw $bh ($bh / 2 - 0.01)))
    if ($s -ge 32) {
        $d = $bh * 0.4; $dark = New-Object System.Drawing.SolidBrush (Colour 255 44)
        foreach ($i in -1, 0, 1) { $g.FillEllipse($dark, [single]($s / 2 + $i * $bw * 0.25 - $d / 2), [single]($by + ($bh - $d) / 2), [single]$d, [single]$d) }
    }
    $g.Dispose(); $ms = New-Object System.IO.MemoryStream
    if ($s -eq 256) { $b.Save($ms, 'Png') } else {
        # Not every program reads PNG in the small ones: a plain bitmap, bottom row first, and its empty mask.
        $n = New-Object System.IO.BinaryWriter $ms
        $n.Write([uint32]40); $n.Write([int]$s); $n.Write([int]($s * 2)); $n.Write([uint16]1); $n.Write([uint16]32)
        foreach ($v in 1..6) { $n.Write([uint32]0) }
        for ($y = $s - 1; $y -ge 0; $y--) { for ($x = 0; $x -lt $s; $x++) { $n.Write($b.GetPixel($x, $y).ToArgb()) } }
        $n.Write((New-Object byte[] ([math]::Ceiling($s / 32) * 4 * $s)))
    }
    , $ms.ToArray()
}
$f = New-Object System.IO.MemoryStream; $o = New-Object System.IO.BinaryWriter $f
$o.Write([uint16]0); $o.Write([uint16]1); $o.Write([uint16]$sizes.Count); $at = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $side = [byte]($sizes[$i] % 256)
    $o.Write($side); $o.Write($side); $o.Write([uint16]0); $o.Write([uint16]1); $o.Write([uint16]32)
    $o.Write([uint32]$images[$i].Length); $o.Write([uint32]$at); $at += $images[$i].Length
}
foreach ($i in $images) { $o.Write([byte[]]$i) }
[System.IO.File]::WriteAllBytes($out, $f.ToArray()); "$out $($f.Length) bytes"
