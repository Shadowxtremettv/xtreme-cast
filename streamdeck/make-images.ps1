# Draws the Stream Deck plugin images (Atlas look: violet on night, gold when on air) and packages
# streamdeck\com.xtremecast.studio.sdPlugin into assets\xtreme-cast.streamDeckPlugin (a zip Stream Deck installs).
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.IO.Compression.FileSystem
$root = Split-Path $MyInvocation.MyCommand.Path
$dir = Join-Path $root "com.xtremecast.studio.sdPlugin\imgs"
New-Item -ItemType Directory -Force $dir | Out-Null

function RoundRect($g, $x, $y, $w, $h, $r, $brush) {
  $p = New-Object System.Drawing.Drawing2D.GraphicsPath
  $p.AddArc($x, $y, $r, $r, 180, 90); $p.AddArc($x + $w - $r, $y, $r, $r, 270, 90)
  $p.AddArc($x + $w - $r, $y + $h - $r, $r, $r, 0, 90); $p.AddArc($x, $y + $h - $r, $r, $r, 90, 90); $p.CloseFigure()
  $g.FillPath($brush, $p)
}
# kind: scene | scene-on | next | prev | transition | plugin | category ; bg: draw the tile
function Draw($name, $size, $kind, $bg) {
  $bmp = New-Object System.Drawing.Bitmap $size, $size
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.SmoothingMode = "AntiAlias"; $g.TextRenderingHint = "AntiAliasGridFit"
  $g.Clear([System.Drawing.Color]::Transparent)
  $s = $size / 72.0
  $violet = [System.Drawing.Color]::FromArgb(255, 167, 139, 250)
  $gold = [System.Drawing.Color]::FromArgb(255, 245, 199, 107)
  $ink = if ($kind -eq "scene-on") { $gold } else { $violet }
  if ($bg) {
    $top = if ($kind -eq "scene-on") { [System.Drawing.Color]::FromArgb(255, 70, 22, 34) } else { [System.Drawing.Color]::FromArgb(255, 29, 24, 70) }
    $bot = [System.Drawing.Color]::FromArgb(255, 10, 9, 25)
    $lg = New-Object System.Drawing.Drawing2D.LinearGradientBrush (New-Object System.Drawing.Rectangle 0, 0, $size, $size), $top, $bot, 90
    $g.FillRectangle($lg, 0, 0, $size, $size)
  }
  $pen = New-Object System.Drawing.Pen $ink, ([Math]::Max(1.5, 3.2 * $s))
  $pen.StartCap = "Round"; $pen.EndCap = "Round"; $pen.LineJoin = "Round"
  $fill = New-Object System.Drawing.SolidBrush $ink
  $cx = $size / 2; $cy = if ($bg -and $kind -like "scene*") { 26 * $s } else { $size / 2 }
  switch -Wildcard ($kind) {
    "scene*" {
      # a little screen with a layout inside
      $w = 34 * $s; $h = 22 * $s
      $g.DrawRectangle($pen, [float]($cx - $w / 2), [float]($cy - $h / 2), [float]$w, [float]$h)
      $g.DrawLine($pen, [float]($cx - $w / 2), [float]($cy + $h / 6), [float]($cx + $w / 2), [float]($cy + $h / 6))
      $g.DrawLine($pen, [float]($cx + $w / 6), [float]($cy - $h / 2), [float]($cx + $w / 6), [float]($cy + $h / 6))
      if ($kind -eq "scene-on") { $g.FillEllipse((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 255, 59, 92))), [float]($cx + $w / 2 - 4 * $s), [float]($cy - $h / 2 - 6 * $s), [float](10 * $s), [float](10 * $s)) }
    }
    "next" { $g.DrawLines($pen, [System.Drawing.PointF[]]@((New-Object System.Drawing.PointF ($cx - 8 * $s), ($cy - 14 * $s)), (New-Object System.Drawing.PointF ($cx + 8 * $s), $cy), (New-Object System.Drawing.PointF ($cx - 8 * $s), ($cy + 14 * $s)))) }
    "prev" { $g.DrawLines($pen, [System.Drawing.PointF[]]@((New-Object System.Drawing.PointF ($cx + 8 * $s), ($cy - 14 * $s)), (New-Object System.Drawing.PointF ($cx - 8 * $s), $cy), (New-Object System.Drawing.PointF ($cx + 8 * $s), ($cy + 14 * $s)))) }
    "transition" {
      $g.DrawLine($pen, [float]($cx - 16 * $s), [float]($cy - 7 * $s), [float]($cx + 14 * $s), [float]($cy - 7 * $s))
      $g.DrawLines($pen, [System.Drawing.PointF[]]@((New-Object System.Drawing.PointF ($cx + 7 * $s), ($cy - 14 * $s)), (New-Object System.Drawing.PointF ($cx + 14 * $s), ($cy - 7 * $s)), (New-Object System.Drawing.PointF ($cx + 7 * $s), $cy)))
      $g.DrawLine($pen, [float]($cx + 16 * $s), [float]($cy + 9 * $s), [float]($cx - 14 * $s), [float]($cy + 9 * $s))
      $g.DrawLines($pen, [System.Drawing.PointF[]]@((New-Object System.Drawing.PointF ($cx - 7 * $s), ($cy + 2 * $s)), (New-Object System.Drawing.PointF ($cx - 14 * $s), ($cy + 9 * $s)), (New-Object System.Drawing.PointF ($cx - 7 * $s), ($cy + 16 * $s))))
    }
    default {
      # plugin / category: an "X" mark
      if ($bg) { RoundRect $g 0 0 $size $size ([int](18 * $s)) (New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 29, 24, 70))) }
      $p2 = New-Object System.Drawing.Pen $violet, ([Math]::Max(2, 9 * $s)); $p2.StartCap = "Round"; $p2.EndCap = "Round"
      $g.DrawLine($p2, [float](20 * $s), [float](20 * $s), [float](52 * $s), [float](52 * $s))
      $p3 = New-Object System.Drawing.Pen $gold, ([Math]::Max(2, 9 * $s)); $p3.StartCap = "Round"; $p3.EndCap = "Round"
      $g.DrawLine($p3, [float](52 * $s), [float](20 * $s), [float](20 * $s), [float](52 * $s))
    }
  }
  $g.Dispose()
  $bmp.Save((Join-Path $dir $name), [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
}
foreach ($k in "scene", "scene-on", "next", "prev", "transition") {
  Draw "key-$k.png" 72 $k $true; Draw "key-$k@2x.png" 144 $k $true
}
foreach ($k in "scene", "next", "prev", "transition") {
  # action list icons: white-ish line art on transparent, 20 / 40 px
  Draw "action-$k.png" 20 $k $false; Draw "action-$k@2x.png" 40 $k $false
}
Draw "plugin.png" 256 "plugin" $true; Draw "plugin@2x.png" 512 "plugin" $true
Draw "category.png" 28 "plugin" $false; Draw "category@2x.png" 56 "plugin" $false

# Package: a .streamDeckPlugin is a zip whose root is the .sdPlugin folder.
$assets = Join-Path (Split-Path $root) "assets"
$out = Join-Path $assets "xtreme-cast.streamDeckPlugin"
if (Test-Path $out) { Remove-Item $out -Force }
# tar (bsdtar, built into Windows 10+) writes standard zip paths with forward slashes.
Push-Location $root
& (Join-Path $env:SystemRoot "System32\tar.exe") -c --format zip -f $out com.xtremecast.studio.sdPlugin
Pop-Location
Get-Item $out | Select-Object Name, Length
