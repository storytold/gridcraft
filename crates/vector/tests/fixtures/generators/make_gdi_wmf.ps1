<#
.SYNOPSIS
    Generate the committed GDI WMF fixtures with the stock Windows GDI API.

.DESCRIPTION
    GC-EMF-003C-R4. Each fixture is recorded by CreateMetaFileW on this
    machine; no record bytes, object handles or colours are hand-written.

    Common coordinate system (every file): MM_ANISOTROPIC,
    SetWindowOrgEx(0, 0), SetWindowExtEx(1000, 800). Shapes below use those
    logical units. A placeable variant of gdi_mixed.wmf is made by
    prepending an Aldus placeable header (bounding box 0,0,1000,800,
    1440 units per inch, XOR checksum of the first ten words); the standard
    GDI records behind it are not modified.

    Provenance: our own work, generated 2026-12-10 by this script. Licence
    MIT OR Apache-2.0, like the rest of the fixtures. Re-running needs a
    Windows machine with PowerShell; the committed .wmf files are what
    cargo test uses, so tests do not need GDI.

    Interior sample points (logical units, y down) the drawing is made for:
      gdi_rect.wmf          blue  RGB(0x33,0x66,0xCC) rect (100,100)-(500,400), centre (300,250)
      gdi_fills.wmf         red   RGB(220,40,40)     rect (80,80)-(380,340),    centre (230,210)
                            green RGB(30,170,80)    ellipse (450,80)-(750,340), centre (600,210)
                            blue  RGB(40,80,220)    polygon (200,650),(500,420),(800,650), centroid (500,573)
      gdi_strokes.wmf       red   pen width 24  rect top edge centre (255,90)
                            green pen width 12  ellipse top (700,90)
                            blue  pen width 36  polygon left edge midpoint (340,555)
                            magenta pen width 8 line (80,760)-(920,760), midpoint (500,760)
      gdi_mixed.wmf         orange RGB(240,150,30)  rect (80,80)-(430,330), centre (255,205)
                            teal   RGB(0,170,170)   ellipse (540,80)-(920,330), centre (730,205)
                            purple RGB(150,60,200)  polygon (140,700),(420,440),(700,700), centroid (420,613)
                            dark blue pen width 10  line (760,700)-(950,430), midpoint (855,565)
    All filled shapes also get a black pen of width 6, except where noted:
    recorded pens are solid.

.PARAMETER OutDir
    Directory the .wmf files are written to. Defaults to the fixtures
    directory (the parent of generators/).
#>
param(
    [string]$OutDir = (Split-Path -Parent $PSScriptRoot)
)

$ErrorActionPreference = 'Stop'
$OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class GdiMakeWmf
{
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int x, y; }
    [StructLayout(LayoutKind.Sequential)] public struct LOGBRUSH { public uint bsStyle; public uint bsColor; public UIntPtr bsHatch; }

    const int MM_ANISOTROPIC = 8;
    const int PS_SOLID = 0;
    const int PS_NULL = 5;
    const uint BS_SOLID = 0;
    const uint BS_NULL = 1;
    const int BLACK_PEN = 7;
    const int WHITE_BRUSH = 0;

    [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateMetaFileW(string lpFileName);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int SetMapMode(IntPtr hdc, int mode);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetWindowOrgEx(IntPtr hdc, int x, int y, out POINT old);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetWindowExtEx(IntPtr hdc, int x, int y, out POINT old);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CreateSolidBrush(uint color);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CreateBrushIndirect(ref LOGBRUSH brush);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CreatePen(int style, int width, uint color);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr SelectObject(IntPtr hdc, IntPtr obj);
    [DllImport("gdi32.dll")] static extern IntPtr GetStockObject(int id);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool Rectangle(IntPtr hdc, int l, int t, int r, int b);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool Ellipse(IntPtr hdc, int l, int t, int r, int b);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool Polygon(IntPtr hdc, POINT[] pts, int count);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool MoveToEx(IntPtr hdc, int x, int y, IntPtr old);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool LineTo(IntPtr hdc, int x, int y);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CloseMetaFile(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern uint GetMetaFileBitsEx(IntPtr hmf, uint size, byte[] data);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteMetaFile(IntPtr hmf);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteObject(IntPtr obj);

    static uint Rgb(int r, int g, int b) { return (uint)(r | (g << 8) | (b << 16)); }
    static void Check(bool ok, string what) { if (!ok) throw new Exception(what + " failed, GetLastWin32Error=" + Marshal.GetLastWin32Error()); }
    static void CheckObj(IntPtr h, string what) { if (h == IntPtr.Zero || h == (IntPtr)(-1)) throw new Exception(what + " failed, GetLastWin32Error=" + Marshal.GetLastWin32Error()); }

    static IntPtr Pen(int width, uint color) { IntPtr p = CreatePen(PS_SOLID, width, color); CheckObj(p, "CreatePen"); return p; }
    static IntPtr SolidBrush(uint color) { IntPtr b = CreateSolidBrush(color); CheckObj(b, "CreateSolidBrush"); return b; }
    static IntPtr NullBrush() { LOGBRUSH lb = new LOGBRUSH(); lb.bsStyle = BS_NULL; lb.bsColor = 0; lb.bsHatch = UIntPtr.Zero; IntPtr b = CreateBrushIndirect(ref lb); CheckObj(b, "CreateBrushIndirect(null)"); return b; }
    static IntPtr NullPen() { IntPtr p = CreatePen(PS_NULL, 0, 0); CheckObj(p, "CreatePen(null)"); return p; }
    static void Select(IntPtr dc, IntPtr obj) { IntPtr prev = SelectObject(dc, obj); if (prev == IntPtr.Zero || prev == (IntPtr)(-1)) throw new Exception("SelectObject failed, GetLastWin32Error=" + Marshal.GetLastWin32Error()); }

    // Runs one drawing against a fresh metafile DC: MM_ANISOTROPIC, window
    // origin (0,0), window extent 1000x800. Returns the standard WMF bytes.
    static byte[] Record(Action<IntPtr, List<IntPtr>> draw)
    {
        IntPtr dc = CreateMetaFileW(null);
        CheckObj(dc, "CreateMetaFileW");
        List<IntPtr> owned = new List<IntPtr>();
        try {
            if (SetMapMode(dc, MM_ANISOTROPIC) == 0) throw new Exception("SetMapMode failed, GetLastWin32Error=" + Marshal.GetLastWin32Error());
            POINT oldPt;
            Check(SetWindowOrgEx(dc, 0, 0, out oldPt), "SetWindowOrgEx");
            Check(SetWindowExtEx(dc, 1000, 800, out oldPt), "SetWindowExtEx");
            draw(dc, owned);
            // Restore stock objects before deleting our own, so nothing we
            // delete is still selected into the metafile DC.
            Select(dc, GetStockObject(BLACK_PEN));
            Select(dc, GetStockObject(WHITE_BRUSH));
        } catch {
            CloseMetaFile(dc);
            foreach (IntPtr o in owned) DeleteObject(o);
            throw;
        }
        IntPtr hmf = CloseMetaFile(dc);
        if (hmf == IntPtr.Zero) {
            foreach (IntPtr o in owned) DeleteObject(o);
            throw new Exception("CloseMetaFile failed, GetLastWin32Error=" + Marshal.GetLastWin32Error());
        }
        uint size = GetMetaFileBitsEx(hmf, 0, null);
        if (size == 0) { DeleteMetaFile(hmf); foreach (IntPtr o in owned) DeleteObject(o); throw new Exception("GetMetaFileBitsEx(size) failed, GetLastWin32Error=" + Marshal.GetLastWin32Error()); }
        byte[] bits = new byte[size];
        uint got = GetMetaFileBitsEx(hmf, size, bits);
        bool okDel = DeleteMetaFile(hmf);
        foreach (IntPtr o in owned) DeleteObject(o);
        if (got != size) throw new Exception("GetMetaFileBitsEx returned " + got + ", expected " + size);
        if (!okDel) throw new Exception("DeleteMetaFile failed, GetLastWin32Error=" + Marshal.GetLastWin32Error());
        return bits;
    }

    static POINT P(int x, int y) { POINT p = new POINT(); p.x = x; p.y = y; return p; }

    public static byte[] Rect()
    {
        return Record((dc, owned) => {
            IntPtr brush = SolidBrush(Rgb(0x33, 0x66, 0xCC)); owned.Add(brush);
            IntPtr pen = Pen(8, Rgb(0, 0, 0)); owned.Add(pen);
            Select(dc, brush); Select(dc, pen);
            Check(Rectangle(dc, 100, 100, 500, 400), "Rectangle");
        });
    }

    public static byte[] Fills()
    {
        return Record((dc, owned) => {
            IntPtr pen = Pen(6, Rgb(0, 0, 0)); owned.Add(pen);
            IntPtr red = SolidBrush(Rgb(220, 40, 40)); owned.Add(red);
            IntPtr green = SolidBrush(Rgb(30, 170, 80)); owned.Add(green);
            IntPtr blue = SolidBrush(Rgb(40, 80, 220)); owned.Add(blue);
            Select(dc, pen);
            Select(dc, red); Check(Rectangle(dc, 80, 80, 380, 340), "Rectangle");
            Select(dc, green); Check(Ellipse(dc, 450, 80, 750, 340), "Ellipse");
            Select(dc, blue); Check(Polygon(dc, new POINT[] { P(200, 650), P(500, 420), P(800, 650) }, 3), "Polygon");
        });
    }

    public static byte[] Strokes()
    {
        return Record((dc, owned) => {
            IntPtr brush = NullBrush(); owned.Add(brush);
            IntPtr red = Pen(24, Rgb(220, 40, 40)); owned.Add(red);
            IntPtr green = Pen(12, Rgb(30, 170, 80)); owned.Add(green);
            IntPtr blue = Pen(36, Rgb(40, 80, 220)); owned.Add(blue);
            IntPtr magenta = Pen(8, Rgb(200, 40, 160)); owned.Add(magenta);
            Select(dc, brush);
            Select(dc, red); Check(Rectangle(dc, 90, 90, 420, 350), "Rectangle");
            Select(dc, green); Check(Ellipse(dc, 520, 90, 880, 350), "Ellipse");
            Select(dc, blue); Check(Polygon(dc, new POINT[] { P(180, 680), P(500, 430), P(820, 680) }, 3), "Polygon");
            Select(dc, magenta);
            Check(MoveToEx(dc, 80, 760, IntPtr.Zero), "MoveToEx");
            Check(LineTo(dc, 920, 760), "LineTo");
        });
    }

    public static byte[] Mixed()
    {
        return Record((dc, owned) => {
            IntPtr pen = Pen(6, Rgb(20, 20, 20)); owned.Add(pen);
            IntPtr orange = SolidBrush(Rgb(240, 150, 30)); owned.Add(orange);
            IntPtr teal = SolidBrush(Rgb(0, 170, 170)); owned.Add(teal);
            IntPtr purple = SolidBrush(Rgb(150, 60, 200)); owned.Add(purple);
            IntPtr linePen = Pen(10, Rgb(30, 30, 160)); owned.Add(linePen);
            IntPtr nullPen = NullPen(); owned.Add(nullPen);
            Select(dc, pen);
            Select(dc, orange); Check(Rectangle(dc, 80, 80, 430, 330), "Rectangle");
            Select(dc, teal); Check(Ellipse(dc, 540, 80, 920, 330), "Ellipse");
            Select(dc, purple); Check(Polygon(dc, new POINT[] { P(140, 700), P(420, 440), P(700, 700) }, 3), "Polygon");
            Select(dc, linePen);
            Check(MoveToEx(dc, 760, 700, IntPtr.Zero), "MoveToEx");
            Check(LineTo(dc, 950, 430), "LineTo");
            // Touch GetStockObject-free path: reselect the dark pen so the
            // null pen above is exercised as a created-but-unused object.
            Select(dc, nullPen); Select(dc, pen);
        });
    }
}
"@

function Write-Wmf([string]$Name, [byte[]]$Bytes) {
    $path = Join-Path $OutDir $Name
    [System.IO.File]::WriteAllBytes($path, $Bytes)
    $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    "{0} {1} bytes sha256={2}" -f $path, $Bytes.Length, $hash
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Write-Wmf 'gdi_rect.wmf' ([GdiMakeWmf]::Rect())
Write-Wmf 'gdi_fills.wmf' ([GdiMakeWmf]::Fills())
Write-Wmf 'gdi_strokes.wmf' ([GdiMakeWmf]::Strokes())
$mixed = [GdiMakeWmf]::Mixed()
Write-Wmf 'gdi_mixed.wmf' $mixed

# Placeable variant: prepend the Aldus header only; records stay untouched.
$head = [System.Collections.Generic.List[byte]]::new()
$head.AddRange([byte[]](0xD7, 0xCD, 0xC6, 0x9A))  # Aldus key 0x9AC6CDD7, little-endian
$head.AddRange([BitConverter]::GetBytes([uint16]0))          # hwnd: none
foreach ($v in 0, 0, 1000, 800) { $head.AddRange([BitConverter]::GetBytes([int16]$v)) }  # left, top, right, bottom
$head.AddRange([BitConverter]::GetBytes([uint16]1440))       # units per inch
$head.AddRange([BitConverter]::GetBytes([uint32]0))          # reserved
$checksum = [uint16]0
for ($i = 0; $i -lt $head.Count; $i += 2) { $checksum = $checksum -bxor [BitConverter]::ToUInt16($head.ToArray(), $i) }
$head.AddRange([BitConverter]::GetBytes([uint16]$checksum))
$placeable = [System.Collections.Generic.List[byte]]::new($head)
$placeable.AddRange($mixed)
Write-Wmf 'gdi_mixed_placeable.wmf' ($placeable.ToArray())
