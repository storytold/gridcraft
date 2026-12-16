<#
.SYNOPSIS
    Generate real EMF+ Only and EMF+ Dual fixtures through Windows GDI+
    (System.Drawing.Imaging.Metafile), plus independent GDI+ playback PNGs.
    GC-EMF-007 §5/§6. Run with Windows PowerShell 5.1 (System.Drawing in-box):
      powershell.exe -NoProfile -ExecutionPolicy Bypass -File gen_plus.ps1
#>
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\System.Drawing.dll", "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\System.dll" -TypeDefinition @"
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;

public static class GenPlus
{
    static Bitmap SrcBitmap()
    {
        var b = new Bitmap(120, 80);
        using (var g = Graphics.FromImage(b))
        {
            g.FillRectangle(Brushes.SteelBlue, 0, 0, 120, 80);
            g.FillEllipse(Brushes.Yellow, 30, 15, 60, 50);
            g.DrawString("BITS", new Font("Arial", 14f), Brushes.Black, 35, 32);
        }
        return b;
    }

    static Bitmap TileBitmap()
    {
        var b = new Bitmap(40, 40);
        using (var g = Graphics.FromImage(b))
        {
            g.FillRectangle(Brushes.Magenta, 0, 0, 40, 40);
            g.FillRectangle(Brushes.Cyan, 0, 0, 20, 20);
            g.FillRectangle(Brushes.Cyan, 20, 20, 20, 20);
        }
        return b;
    }

    public static void Scenario(int kind, Graphics g)
    {
        var black = Pens.Black;
        switch (kind)
        {
            case 0: // rectangle/ellipse
                g.FillRectangle(Brushes.Red, 80, 80, 300, 180);
                g.FillEllipse(Brushes.LimeGreen, 450, 80, 300, 200);
                g.DrawEllipse(new Pen(Color.Blue, 6f), 80, 350, 300, 180);
                g.DrawRectangle(black, 450, 350, 300, 180);
                break;
            case 1: // line/polyline
                g.DrawLine(new Pen(Color.Black, 4f), 50, 50, 400, 300);
                g.DrawPolygon(new Pen(Color.Red, 5f), new Point[] { new Point(500, 60), new Point(700, 260), new Point(550, 420), new Point(430, 200) });
                g.DrawLines(new Pen(Color.Blue, 3f), new Point[] { new Point(80, 600), new Point(300, 500), new Point(520, 620), new Point(760, 520) });
                break;
            case 2: // bezier paths
                using (var path = new GraphicsPath())
                {
                    path.AddBezier(80, 400, 300, 60, 500, 700, 900, 300);
                    path.AddBezier(900, 300, 700, 80, 400, 650, 80, 400);
                    g.FillPath(new SolidBrush(Color.FromArgb(220, 40, 40)), path);
                    g.DrawPath(new Pen(Color.Black, 4f), path);
                }
                g.DrawBezier(new Pen(Color.DarkGreen, 5f), 100, 650, 350, 450, 600, 750, 880, 560);
                break;
            case 3: // dashed strokes
                foreach (var style in new[] { DashStyle.Dash, DashStyle.Dot, DashStyle.DashDot, DashStyle.DashDotDot })
                {
                    var p = new Pen(Color.Blue, 6f) { DashStyle = style };
                    g.DrawLine(p, 60, 120, 900, 120 + (int)(Array.IndexOf(new[] { DashStyle.Dash, DashStyle.Dot, DashStyle.DashDot, DashStyle.DashDotDot }, style) * 120));
                }
                break;
            case 4: // alpha blending
                g.FillRectangle(Brushes.White, 0, 0, 1000, 800);
                g.FillRectangle(new SolidBrush(Color.FromArgb(140, 255, 0, 0)), 100, 100, 400, 300);
                g.FillRectangle(new SolidBrush(Color.FromArgb(140, 0, 0, 255)), 300, 250, 400, 300);
                g.FillEllipse(new SolidBrush(Color.FromArgb(120, 0, 200, 0)), 250, 450, 350, 250);
                break;
            case 5: // linear gradient
                using (var br = new LinearGradientBrush(new Rectangle(80, 80, 700, 300), Color.Red, Color.Blue, LinearGradientMode.Horizontal))
                {
                    var blend = new ColorBlend(3);
                    blend.Positions = new float[] { 0f, 0.5f, 1f };
                    blend.Colors = new Color[] { Color.Yellow, Color.Red, Color.Blue };
                    br.InterpolationColors = blend;
                    g.FillRectangle(br, 80, 80, 700, 300);
                }
                g.DrawRectangle(black, 80, 80, 700, 300);
                break;
            case 6: // texture brush
                using (var tile = TileBitmap())
                using (var br = new TextureBrush(tile))
                {
                    g.FillRectangle(br, 100, 100, 600, 400);
                }
                g.DrawRectangle(black, 100, 100, 600, 400);
                break;
            case 7: // affine bitmap
                using (var bmp = SrcBitmap())
                {
                    g.TranslateTransform(500, 380);
                    g.RotateTransform(30f);
                    g.DrawImage(bmp, -240, -160, 480, 320);
                }
                break;
            case 8: // transform combo
                g.TranslateTransform(200, 150);
                g.RotateTransform(20f);
                g.ScaleTransform(1.4f, 0.8f);
                g.FillRectangle(Brushes.Orange, 0, 0, 300, 200);
                g.FillEllipse(Brushes.Purple, 320, 20, 220, 160);
                break;
            case 9: // clipping
                g.SetClip(new Rectangle(80, 80, 500, 350));
                g.FillRectangle(Brushes.Teal, 0, 0, 1000, 800);
                using (var path = new GraphicsPath())
                {
                    path.AddEllipse(300, 150, 400, 300);
                    g.SetClip(path, CombineMode.Intersect);
                    g.FillRectangle(Brushes.Yellow, 0, 0, 1000, 800);
                }
                g.ResetClip();
                g.FillRectangle(Brushes.Red, 700, 550, 200, 150);
                break;
            case 10: // save/restore
                var st = g.Save();
                g.TranslateTransform(300, 200);
                g.RotateTransform(35f);
                g.FillRectangle(Brushes.DarkOrange, 0, 0, 250, 150);
                g.Restore(st);
                g.FillRectangle(Brushes.Navy, 60, 60, 120, 90);
                g.DrawString("origin?", new Font("Arial", 20f), Brushes.Black, 60, 170);
                break;
            case 11: // latin text + styles
                g.DrawString("Hello, metafile!", new Font("Arial", 36f), Brushes.Black, 60, 80);
                g.DrawString("Bold Italic Under", new Font("Arial", 28f, FontStyle.Bold | FontStyle.Italic | FontStyle.Underline), Brushes.DarkBlue, 60, 200);
                g.DrawString("Small 12pt", new Font("Arial", 12f), Brushes.DarkRed, 60, 300);
                break;
            case 12: // cyrillic text (unicode escapes: PS 5.1 source codepage safe)
                g.DrawString("\\u041F\\u0440\\u0438\\u0432\\u0435\\u0442, \\u043C\\u0438\\u0440!", new Font("Arial", 40f), Brushes.Black, 60, 100);
                g.DrawString("\\u0421\\u044A\\u0435\\u0448\\u044C \\u0436\\u0435 \\u0435\\u0449\\u0451 \\u044D\\u0442\\u0438\\u0445 \\u043C\\u044F\\u0433\\u043A\\u0438\\u0445 \\u0444\\u0440\\u0430\\u043D\\u0446\\u0443\\u0437\\u0441\\u043A\\u0438\\u0445 \\u0431\\u0443\\u043B\\u043E\\u043A.", new Font("Arial", 24f), Brushes.DarkBlue, 60, 220);
                break;
            case 13: // engineering symbols
                g.DrawString("\\u0414\\u0438\\u0430\\u043C\\u0435\\u0442\\u0440 \\u00D850 \\u043C\\u043C, \\u0434\\u043E\\u043F\\u0443\\u0441\\u043A \\u00B10.5", new Font("Arial", 32f), Brushes.DarkBlue, 60, 100);
                g.DrawString("sqrt(2) \\u2248 1.414; \\u03B1 \\u03B2 \\u03B3 \\u03A9 \\u00B0", new Font("Consolas", 28f), Brushes.DarkRed, 60, 200);
                break;
            default: // 14 mixed
                using (var br = new LinearGradientBrush(new Rectangle(0, 0, 1000, 800), Color.LightYellow, Color.LightSteelBlue, LinearGradientMode.ForwardDiagonal))
                    g.FillRectangle(br, 0, 0, 1000, 800);
                g.FillEllipse(new SolidBrush(Color.FromArgb(160, 200, 40, 40)), 80, 80, 380, 260);
                using (var bmp = SrcBitmap())
                {
                    g.TranslateTransform(700, 500);
                    g.RotateTransform(-18f);
                    g.DrawImage(bmp, -150, -100, 300, 200);
                    g.ResetTransform();
                }
                g.DrawString("Mixed \\u0442\\u0435\\u043A\\u0441\\u0442 42", new Font("Arial", 30f, FontStyle.Bold), Brushes.Black, 80, 560);
                g.DrawRectangle(new Pen(Color.Black, 5f) { DashStyle = DashStyle.Dash }, 80, 80, 380, 260);
                break;
        }
    }

    public static void Make(string label, int kind, string dir)
    {
        foreach (var mode in new[] { "only", "dual" })
        {
            var path = Path.Combine(dir, label + "-" + mode + ".emf");
            var rect = new Rectangle(0, 0, 1000, 800);
            using (var bmp = new Bitmap(10, 10))
            using (var g = Graphics.FromImage(bmp))
            {
                var hdc = g.GetHdc();
                try
                {
                    var type = mode == "only" ? EmfType.EmfPlusOnly : EmfType.EmfPlusDual;
                    using (var mf = new Metafile(path, hdc, new RectangleF(rect.X, rect.Y, rect.Width, rect.Height), MetafileFrameUnit.Pixel, type, "GC-EMF-007 " + label))
                    {
                        var mg = Graphics.FromImage(mf);
                        try { Scenario(kind, mg); }
                        finally { mg.Dispose(); }
                    }
                }
                finally { g.ReleaseHdc(hdc); }
            }
            Console.WriteLine("wrote " + path + " " + new FileInfo(path).Length);
        }
    }

    public static void PlayPlus(string emfPath, string pngPath)
    {
        using (var mf = new Metafile(emfPath))
        using (var bmp = new Bitmap(1000, 800))
        using (var g = Graphics.FromImage(bmp))
        {
            g.FillRectangle(Brushes.White, 0, 0, 1000, 800);
            g.DrawImage(mf, new Rectangle(0, 0, 1000, 800));
            bmp.Save(pngPath, ImageFormat.Png);
        }
    }
}
"@

# GC-EMF-011B CR-024: repo copy generating only the three committed
# fixtures (emfplus_shapes_only / emfplus_shapes_dual / emfplus_text_only)
# with their repository names; the 007 original generated 15 scenario
# pairs. Usage: gen_plus.ps1 [outdir]   (default: fixtures dir)
$dir = if ($args.Count -ge 1) { $args[0] } else { (Resolve-Path (Join-Path $PSScriptRoot "..")).Path }
New-Item -ItemType Directory -Force -Path $dir | Out-Null
[GenPlus]::Make("shapes", 0, $dir)
[GenPlus]::Make("text-latin", 11, $dir)
Move-Item -Force (Join-Path $dir "shapes-only.emf") (Join-Path $dir "emfplus_shapes_only.emf")
Move-Item -Force (Join-Path $dir "shapes-dual.emf") (Join-Path $dir "emfplus_shapes_dual.emf")
Move-Item -Force (Join-Path $dir "text-latin-only.emf") (Join-Path $dir "emfplus_text_only.emf")
Remove-Item -Force (Join-Path $dir "text-latin-dual.emf") -ErrorAction SilentlyContinue
"gen done"
