param(
    [string]$PreviewDir = ""
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

$Root = Split-Path -Parent $PSScriptRoot
$IconPath = Join-Path $Root "src-tauri\icons\icon.png"
$NsisDir = Join-Path $Root "src-tauri\nsis"
New-Item -ItemType Directory -Force -Path $NsisDir | Out-Null

if (-not (Test-Path $IconPath)) {
    throw "Source icon not found: $IconPath"
}

function New-RoundedRectPath([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
    $p = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = [Math]::Min($r * 2.0, [Math]::Min($w, $h))
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    return $p
}

function Save-DownsampledBmp24([System.Drawing.Bitmap]$HiRes, [int]$TargetW, [int]$TargetH, [string]$BmpPath, [string]$PngPreviewPath) {
    $out = New-Object System.Drawing.Bitmap($TargetW, $TargetH, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [System.Drawing.Graphics]::FromImage($out)
    try {
        $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
        $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        $g.DrawImage($HiRes, 0, 0, $TargetW, $TargetH)
    } finally {
        $g.Dispose()
    }
    $out.Save($BmpPath, [System.Drawing.Imaging.ImageFormat]::Bmp)
    if ($PngPreviewPath) {
        $previewParent = Split-Path -Parent $PngPreviewPath
        if ($previewParent) { New-Item -ItemType Directory -Force -Path $previewParent | Out-Null }
        $out.Save($PngPreviewPath, [System.Drawing.Imaging.ImageFormat]::Png)
    }
    $out.Dispose()
}

$logo = [System.Drawing.Image]::FromFile($IconPath)

try {
    # =========================================================================
    # 1. Sidebar Artwork: 328 x 628 (2x HiDPI of 164 x 314), 4x supersampled
    # =========================================================================
    $sTargetW = 328
    $sTargetH = 628
    $scale = 4
    $W = $sTargetW * $scale
    $H = $sTargetH * $scale

    $canvas = New-Object System.Drawing.Bitmap($W, $H, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($canvas)
    try {
        $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit

        # Deep warm charcoal-espresso vertical gradient
        $bgRect = New-Object System.Drawing.Rectangle(0, 0, $W, $H)
        $bgBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
            (New-Object System.Drawing.Point(0, 0)),
            (New-Object System.Drawing.Point(0, $H)),
            [System.Drawing.Color]::FromArgb(255, 43, 28, 23),
            [System.Drawing.Color]::FromArgb(255, 15, 10, 9)
        )
        $blend = New-Object System.Drawing.Drawing2D.ColorBlend(3)
        $blend.Colors = @(
            [System.Drawing.Color]::FromArgb(255, 46, 29, 23),
            [System.Drawing.Color]::FromArgb(255, 26, 18, 16),
            [System.Drawing.Color]::FromArgb(255, 14, 10, 9)
        )
        $blend.Positions = @(0.0, 0.48, 1.0)
        $bgBrush.InterpolationColors = $blend
        $g.FillRectangle($bgBrush, $bgRect)
        $bgBrush.Dispose()

        # Ultra-subtle engineering drafting grid lines
        $gridPen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(8, 255, 185, 145), [float](1.0 * $scale))
        $step = 44 * $scale
        for ($gx = $step; $gx -lt $W; $gx += $step) {
            $g.DrawLine($gridPen, $gx, 0, $gx, $H)
        }
        for ($gy = $step; $gy -lt $H; $gy += $step) {
            $g.DrawLine($gridPen, 0, $gy, $W, $gy)
        }
        $gridPen.Dispose()

        # Seamless multi-stop warm rust-orange radial glow behind the floating icon
        $cx = [float]($W * 0.5)
        $cy = [float]($H * 0.33)
        $glowR = [float]($W * 0.85)
        $glowPath = New-Object System.Drawing.Drawing2D.GraphicsPath
        $glowPath.AddEllipse($cx - $glowR, $cy - $glowR, $glowR * 2.0, $glowR * 2.0)
        $glowBrush = New-Object System.Drawing.Drawing2D.PathGradientBrush($glowPath)
        $glowBrush.CenterPoint = New-Object System.Drawing.PointF($cx, $cy)
        $glowBlend = New-Object System.Drawing.Drawing2D.ColorBlend(4)
        $glowBlend.Colors = @(
            [System.Drawing.Color]::FromArgb(0, 234, 88, 12),
            [System.Drawing.Color]::FromArgb(14, 234, 88, 12),
            [System.Drawing.Color]::FromArgb(52, 234, 88, 12),
            [System.Drawing.Color]::FromArgb(95, 245, 110, 35)
        )
        $glowBlend.Positions = @(0.0, 0.38, 0.72, 1.0)
        $glowBrush.InterpolationColors = $glowBlend
        $g.FillPath($glowBrush, $glowPath)
        $glowBrush.Dispose()
        $glowPath.Dispose()

        # Soft multi-layer elevated drop shadow behind the PDF document icon
        $side = [int]($W * 0.54)
        $ix = [int](($W - $side) / 2)
        $iy = [int]($cy - $side / 2)
        for ($layer = 6; $layer -ge 1; $layer--) {
            $spread = $layer * 7 * $scale / 2.0
            $alpha = [int](28 / $layer + 6)
            $shPath = New-RoundedRectPath ($ix + $side * 0.10 - $spread * 0.4) ($iy + $side * 0.08 + $layer * 3) ($side * 0.80 + $spread * 0.8) ($side * 0.90 + $spread * 0.6) ($side * 0.12)
            $shBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb($alpha, 0, 0, 0))
            $g.FillPath($shBrush, $shPath)
            $shBrush.Dispose()
            $shPath.Dispose()
        }

        # Crisp RustPDF document icon
        $g.DrawImage($logo, $ix, $iy, $side, $side)

        # Centered typography
        $sf = New-Object System.Drawing.StringFormat
        $sf.Alignment = [System.Drawing.StringAlignment]::Center
        $sf.LineAlignment = [System.Drawing.StringAlignment]::Near

        # Title: RustPDF
        $titleFont = New-Object System.Drawing.Font("Segoe UI", [float]($W * 0.118), [System.Drawing.FontStyle]::Bold, [System.Drawing.GraphicsUnit]::Pixel)
        $titleBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 255, 255, 255))
        $titleY = [float]($iy + $side + $H * 0.052)
        $g.DrawString("RustPDF", $titleFont, $titleBrush, $cx, $titleY, $sf)
        $titleFont.Dispose()
        $titleBrush.Dispose()

        # Warm rust-orange rounded accent pill bar
        $barW = [float]($W * 0.24)
        $barH = [float]($H * 0.0068)
        $barY = [float]($titleY + $W * 0.175)
        $barPath = New-RoundedRectPath ($cx - $barW / 2.0) $barY $barW $barH ($barH / 2.0)
        $barBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 232, 93, 42))
        $g.FillPath($barBrush, $barPath)
        $barBrush.Dispose()
        $barPath.Dispose()

        # Tagline (2 crisp lines)
        $subFont = New-Object System.Drawing.Font("Segoe UI", [float]($W * 0.058), [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)
        $subBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(245, 235, 220, 212))
        $subY1 = [float]($barY + $H * 0.036)
        $subY2 = [float]($subY1 + $W * 0.088)
        $g.DrawString("PDF Editor & Viewer", $subFont, $subBrush, $cx, $subY1, $sf)
        $g.DrawString("CAD Markup • PKI Sign", $subFont, $subBrush, $cx, $subY2, $sf)
        $subFont.Dispose()
        $subBrush.Dispose()

        # Subtle bottom badge
        $footFont = New-Object System.Drawing.Font("Segoe UI", [float]($W * 0.044), [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)
        $footBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(190, 174, 156, 147))
        $g.DrawString("Open Source • MIT License", $footFont, $footBrush, $cx, [float]($H * 0.905), $sf)
        $footFont.Dispose()
        $footBrush.Dispose()
        $sf.Dispose()

        # Subtle warm right-edge separator so sidebar meets the white right pane crisply
        $edgePen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(75, 232, 93, 42), [float](2.0 * $scale))
        $g.DrawLine($edgePen, $W - $scale, 0, $W - $scale, $H)
        $edgePen.Dispose()
    } finally {
        $g.Dispose()
    }

    $sidebarBmp = Join-Path $NsisDir "sidebar.bmp"
    $sidebarPreview = if ($PreviewDir) { Join-Path $PreviewDir "sidebar-preview.png" } else { "" }
    Save-DownsampledBmp24 $canvas $sTargetW $sTargetH $sidebarBmp $sidebarPreview
    $canvas.Dispose()

    # =========================================================================
    # 2. Header Artwork: 300 x 114 (2x HiDPI of 150 x 57), 4x supersampled
    # =========================================================================
    $hTargetW = 300
    $hTargetH = 114
    $HW = $hTargetW * $scale
    $HH = $hTargetH * $scale

    $hCanvas = New-Object System.Drawing.Bitmap($HW, $HH, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $hg = [System.Drawing.Graphics]::FromImage($hCanvas)
    try {
        $hg.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $hg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $hg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $hg.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality

        # Pure white background matching MUI_BGCOLOR "FFFFFF"
        $hg.Clear([System.Drawing.Color]::White)

        # Crisp right-aligned RustPDF icon with generous vertical & right padding
        $hIconSide = [int]($HH * 0.72)
        $hPadRight = [int]($HH * 0.24)
        $hIx = $HW - $hIconSide - $hPadRight
        $hIy = [int](($HH - $hIconSide) / 2)
        $hg.DrawImage($logo, $hIx, $hIy, $hIconSide, $hIconSide)
    } finally {
        $hg.Dispose()
    }

    $headerBmp = Join-Path $NsisDir "header.bmp"
    $headerPreview = if ($PreviewDir) { Join-Path $PreviewDir "header-preview.png" } else { "" }
    Save-DownsampledBmp24 $hCanvas $hTargetW $hTargetH $headerBmp $headerPreview
    $hCanvas.Dispose()

    Write-Host "Generated:"
    Get-Item $sidebarBmp, $headerBmp | ForEach-Object {
        Write-Host ("  {0} ({1} bytes)" -f $_.FullName, $_.Length)
    }
} finally {
    $logo.Dispose()
}
