param(
    [string]$PreviewDir = ""
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

if (-not ("RustPdfBmpArtist" -as [type])) {
    $artistSrc = @"
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

public static class RustPdfBmpArtist {
    // Classic 8x8 Bayer ordered dithering matrix normalized to [-0.5, +0.5)
    private static readonly int[,] Bayer8 = new int[8, 8] {
        { 0, 32,  8, 40,  2, 34, 10, 42 },
        {48, 16, 56, 24, 50, 18, 58, 26 },
        {12, 44,  4, 36, 14, 46,  6, 38 },
        {60, 28, 52, 20, 62, 30, 54, 22 },
        { 3, 35, 11, 43,  1, 33,  9, 41 },
        {51, 19, 59, 27, 49, 17, 57, 25 },
        {15, 47,  7, 39, 13, 45,  5, 37 },
        {63, 31, 55, 23, 61, 29, 53, 21 }
    };

    private static double Lerp(double a, double b, double t) {
        return a + (b - a) * t;
    }

    public static void PaintSidebarBackdrop(Bitmap bmp) {
        int w = bmp.Width;
        int h = bmp.Height;
        Rectangle rect = new Rectangle(0, 0, w, h);
        BitmapData data = bmp.LockBits(rect, ImageLockMode.WriteOnly, PixelFormat.Format24bppRgb);
        try {
            int stride = Math.Abs(data.Stride);
            byte[] bytes = new byte[stride * h];
            double cx = w * 0.5;
            double cy = h * 0.325;
            double sigma = w * 0.44;
            double invTwoSigmaSq = 1.0 / (2.0 * sigma * sigma);

            for (int y = 0; y < h; y++) {
                double ny = (double)y / Math.Max(1, h - 1);
                // Smooth cubic vertical charcoal-espresso base gradient
                double t = ny;
                double baseR = Lerp(Lerp(42.0, 26.0, t), 14.0, t * t);
                double baseG = Lerp(Lerp(28.0, 18.0, t), 10.0, t * t);
                double baseB = Lerp(Lerp(22.0, 15.0, t),  9.0, t * t);

                int row = y * stride;
                int by = y & 7;
                double dy = y - cy;
                for (int x = 0; x < w; x++) {
                    double dx = x - cx;
                    // True continuous Gaussian glow — zero contour rings or hard ellipse edges
                    double g1 = Math.Exp(-(dx * dx + dy * dy) * invTwoSigmaSq);
                    double g2 = Math.Exp(-(dx * dx + dy * dy) * invTwoSigmaSq * 0.35);
                    double r = baseR + g1 * 74.0 + g2 * 24.0;
                    double g = baseG + g1 * 28.0 + g2 * 10.0;
                    double b = baseB + g1 *  6.0 + g2 *  3.0;

                    double dither = ((Bayer8[by, x & 7] + 0.5) / 64.0 - 0.5) * 1.15;
                    int nr = (int)Math.Round(r + dither);
                    int ng = (int)Math.Round(g + dither);
                    int nb = (int)Math.Round(b + dither);

                    int idx = row + x * 3;
                    bytes[idx]     = (byte)(nb < 0 ? 0 : (nb > 255 ? 255 : nb));
                    bytes[idx + 1] = (byte)(ng < 0 ? 0 : (ng > 255 ? 255 : ng));
                    bytes[idx + 2] = (byte)(nr < 0 ? 0 : (nr > 255 ? 255 : nr));
                }
            }
            Marshal.Copy(bytes, 0, data.Scan0, bytes.Length);
        } finally {
            bmp.UnlockBits(data);
        }
    }

    public static void ApplyOrderedDither24(Bitmap bmp, double strength) {
        if (strength <= 0.0) return;
        int w = bmp.Width;
        int h = bmp.Height;
        Rectangle rect = new Rectangle(0, 0, w, h);
        BitmapData data = bmp.LockBits(rect, ImageLockMode.ReadWrite, PixelFormat.Format24bppRgb);
        try {
            int stride = Math.Abs(data.Stride);
            byte[] bytes = new byte[stride * h];
            Marshal.Copy(data.Scan0, bytes, 0, bytes.Length);
            for (int y = 0; y < h; y++) {
                int row = y * stride;
                int by = y & 7;
                for (int x = 0; x < w; x++) {
                    int idx = row + x * 3;
                    byte b = bytes[idx];
                    byte g = bytes[idx + 1];
                    byte r = bytes[idx + 2];
                    if ((r == 255 && g == 255 && b == 255) || (r == 0 && g == 0 && b == 0)) {
                        continue;
                    }
                    double d = ((Bayer8[by, x & 7] + 0.5) / 64.0 - 0.5) * strength;
                    int nb = (int)Math.Round(b + d);
                    int ng = (int)Math.Round(g + d);
                    int nr = (int)Math.Round(r + d);
                    bytes[idx]     = (byte)(nb < 0 ? 0 : (nb > 255 ? 255 : nb));
                    bytes[idx + 1] = (byte)(ng < 0 ? 0 : (ng > 255 ? 255 : ng));
                    bytes[idx + 2] = (byte)(nr < 0 ? 0 : (nr > 255 ? 255 : nr));
                }
            }
            Marshal.Copy(bytes, 0, data.Scan0, bytes.Length);
        } finally {
            bmp.UnlockBits(data);
        }
    }
}
"@
    $refs = @(
        [System.Drawing.Bitmap].Assembly.Location,
        [System.Runtime.InteropServices.Marshal].Assembly.Location
    ) | Where-Object { $_ } | Select-Object -Unique
    Add-Type -TypeDefinition $artistSrc -ReferencedAssemblies $refs
}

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

$logo = [System.Drawing.Image]::FromFile($IconPath)

try {
    # =========================================================================
    # 1. Sidebar Artwork: 492 x 942 (3x HiDPI of 164 x 314)
    #    - 64-bit continuous Gaussian gradient backdrop + 8x8 Bayer dithering
    #    - 3x supersampled transparent foreground (drop shadow, icon, text)
    # =========================================================================
    $sTargetW = 492
    $sTargetH = 942
    $fgScale = 3
    $W = $sTargetW * $fgScale
    $H = $sTargetH * $fgScale

    $fg = New-Object System.Drawing.Bitmap($W, $H, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($fg)
    try {
        $g.Clear([System.Drawing.Color]::Transparent)
        $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit

        $cx = [float]($W * 0.5)
        $cy = [float]($H * 0.325)

        # Soft multi-layer elevated drop shadow behind the PDF document icon
        $side = [int]($W * 0.48)
        $ix = [int](($W - $side) / 2)
        $iy = [int]($cy - $side / 2)
        for ($layer = 8; $layer -ge 1; $layer--) {
            $spread = $layer * 3.8 * $fgScale
            $alpha = [int](20 / $layer + 3)
            $shPath = New-RoundedRectPath ($ix + $side * 0.11 - $spread * 0.42) ($iy + $side * 0.08 + $layer * 1.8 * $fgScale) ($side * 0.78 + $spread * 0.84) ($side * 0.88 + $spread * 0.65) ($side * 0.13)
            $shBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb($alpha, 0, 0, 0))
            $g.FillPath($shBrush, $shPath)
            $shBrush.Dispose()
            $shPath.Dispose()
        }

        # Crisp RustPDF document icon
        $g.DrawImage($logo, $ix, $iy, $side, $side)

        # Centered typography with clean safe margins
        $sf = New-Object System.Drawing.StringFormat
        $sf.Alignment = [System.Drawing.StringAlignment]::Center
        $sf.LineAlignment = [System.Drawing.StringAlignment]::Near

        $titleFont = New-Object System.Drawing.Font("Segoe UI", [float]($W * 0.112), [System.Drawing.FontStyle]::Bold, [System.Drawing.GraphicsUnit]::Pixel)
        $titleBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 255, 255, 255))
        $titleY = [float]($iy + $side + $H * 0.052)
        $g.DrawString("RustPDF", $titleFont, $titleBrush, $cx, $titleY, $sf)
        $titleFont.Dispose()
        $titleBrush.Dispose()

        # Warm rust-orange rounded accent pill bar
        $barW = [float]($W * 0.22)
        $barH = [float]($H * 0.0064)
        $barY = [float]($titleY + $W * 0.168)
        $barPath = New-RoundedRectPath ($cx - $barW / 2.0) $barY $barW $barH ($barH / 2.0)
        $barBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 232, 93, 42))
        $g.FillPath($barBrush, $barPath)
        $barBrush.Dispose()
        $barPath.Dispose()

        # Crisp subtitle
        $subFont = New-Object System.Drawing.Font("Segoe UI", [float]($W * 0.054), [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)
        $subBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(242, 235, 222, 214))
        $subY1 = [float]($barY + $H * 0.036)
        $subY2 = [float]($subY1 + $W * 0.084)
        $g.DrawString("PDF & Markdown Suite", $subFont, $subBrush, $cx, $subY1, $sf)
        $g.DrawString("Editor • CAD • PKI Sign", $subFont, $subBrush, $cx, $subY2, $sf)
        $subFont.Dispose()
        $subBrush.Dispose()

        # Subtle bottom badge inside generous vertical safe margin
        $footFont = New-Object System.Drawing.Font("Segoe UI", [float]($W * 0.041), [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)
        $footBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(185, 174, 156, 147))
        $g.DrawString("Open Source • MIT License", $footFont, $footBrush, $cx, [float]($H * 0.895), $sf)
        $footFont.Dispose()
        $footBrush.Dispose()
        $sf.Dispose()
    } finally {
        $g.Dispose()
    }

    $sidebarOut = New-Object System.Drawing.Bitmap($sTargetW, $sTargetH, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    [RustPdfBmpArtist]::PaintSidebarBackdrop($sidebarOut)
    $sg = [System.Drawing.Graphics]::FromImage($sidebarOut)
    $sia = New-Object System.Drawing.Imaging.ImageAttributes
    try {
        $sia.SetWrapMode([System.Drawing.Drawing2D.WrapMode]::TileFlipXY)
        $sg.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
        $sg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $sg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $sg.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        $dstRect = New-Object System.Drawing.Rectangle(0, 0, $sTargetW, $sTargetH)
        $sg.DrawImage($fg, $dstRect, 0, 0, $fg.Width, $fg.Height, [System.Drawing.GraphicsUnit]::Pixel, $sia)
    } finally {
        $sia.Dispose()
        $sg.Dispose()
    }
    $fg.Dispose()

    $sidebarBmp = Join-Path $NsisDir "sidebar.bmp"
    $sidebarOut.Save($sidebarBmp, [System.Drawing.Imaging.ImageFormat]::Bmp)
    if ($PreviewDir) {
        New-Item -ItemType Directory -Force -Path $PreviewDir | Out-Null
        $sidebarOut.Save((Join-Path $PreviewDir "sidebar-preview.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    }
    $sidebarOut.Dispose()

    # =========================================================================
    # 2. Header Artwork: 450 x 171 (3x HiDPI of 150 x 57), 3x supersampled
    # =========================================================================
    $hTargetW = 450
    $hTargetH = 171
    $hScale = 3
    $HW = $hTargetW * $hScale
    $HH = $hTargetH * $hScale

    $hCanvas = New-Object System.Drawing.Bitmap($HW, $HH, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $hg = [System.Drawing.Graphics]::FromImage($hCanvas)
    try {
        $hg.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $hg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $hg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $hg.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality

        # Pure white background matching MUI_BGCOLOR "FFFFFF"
        $hg.Clear([System.Drawing.Color]::White)

        $hIconSide = [int]($HH * 0.72)
        $hPadRight = [int]($HH * 0.24)
        $hIx = $HW - $hIconSide - $hPadRight
        $hIy = [int](($HH - $hIconSide) / 2)
        $hg.DrawImage($logo, $hIx, $hIy, $hIconSide, $hIconSide)
    } finally {
        $hg.Dispose()
    }

    $headerOut = New-Object System.Drawing.Bitmap($hTargetW, $hTargetH, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $hdg = [System.Drawing.Graphics]::FromImage($headerOut)
    $hia = New-Object System.Drawing.Imaging.ImageAttributes
    try {
        $hia.SetWrapMode([System.Drawing.Drawing2D.WrapMode]::TileFlipXY)
        $hdg.Clear([System.Drawing.Color]::White)
        $hdg.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
        $hdg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $hdg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $hdg.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        $hdst = New-Object System.Drawing.Rectangle(0, 0, $hTargetW, $hTargetH)
        $hdg.DrawImage($hCanvas, $hdst, 0, 0, $hCanvas.Width, $hCanvas.Height, [System.Drawing.GraphicsUnit]::Pixel, $hia)
    } finally {
        $hia.Dispose()
        $hdg.Dispose()
    }
    $hCanvas.Dispose()
    [RustPdfBmpArtist]::ApplyOrderedDither24($headerOut, 1.0)

    $headerBmp = Join-Path $NsisDir "header.bmp"
    $headerOut.Save($headerBmp, [System.Drawing.Imaging.ImageFormat]::Bmp)
    if ($PreviewDir) {
        New-Item -ItemType Directory -Force -Path $PreviewDir | Out-Null
        $headerOut.Save((Join-Path $PreviewDir "header-preview.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    }
    $headerOut.Dispose()

    Write-Host "Generated:"
    Get-Item $sidebarBmp, $headerBmp | ForEach-Object {
        Write-Host ("  {0} ({1} bytes)" -f $_.FullName, $_.Length)
    }
} finally {
    $logo.Dispose()
}
