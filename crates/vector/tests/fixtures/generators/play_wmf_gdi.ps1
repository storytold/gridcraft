<#
.SYNOPSIS
    Play a WMF through Windows GDI (PlayMetaFile into a DIB section) and
    save the result as PNG. This is the independent reference harness for
    GC-EMF-003C-R4: it shares no code with craft-metafile.

.DESCRIPTION
    The placeable header (22 bytes, key D7 CD C6 9A little-endian) is
    stripped before SetMetaFileBitsEx, because GDI plays standard WMF only.
    The target DC is MM_ANISOTROPIC with viewport extent Width x Height; the
    metafile's own window extent (passed in) is mapped onto it. Background
    is filled white first. PlayMetaFile's return value and every mapping
    call are checked; the status line reports them.

    DIB memory is BGRx; the pixels are copied into a Format32bppRgb bitmap
    (also BGRx in memory) so System.Drawing writes PNG with the right
    channel order. Callers verify the interior colours of known shapes.

.PARAMETER Source
    WMF file (standard or placeable).
.PARAMETER Output
    PNG path to write.
.PARAMETER Width
    Target width in pixels.
.PARAMETER Height
    Target height in pixels.
.PARAMETER WindowWidth
    Window extent recorded in the WMF (x).
.PARAMETER WindowHeight
    Window extent recorded in the WMF (y).
#>
param(
    [Parameter(Mandatory = $true)][string]$Source,
    [Parameter(Mandatory = $true)][string]$Output,
    [Parameter(Mandatory = $true)][int]$Width,
    [Parameter(Mandatory = $true)][int]$Height,
    [Parameter(Mandatory = $true)][int]$WindowWidth,
    [Parameter(Mandatory = $true)][int]$WindowHeight
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class GdiPlayWmf
{
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int left, top, right, bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int x, y; }
    [StructLayout(LayoutKind.Sequential)] public struct BITMAPINFOHEADER
    {
        public uint biSize; public int biWidth; public int biHeight; public ushort biPlanes; public ushort biBitCount;
        public uint biCompression; public uint biSizeImage; public int biXPelsPerMeter; public int biYPelsPerMeter;
        public uint biClrUsed; public uint biClrImportant;
    }

    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr SetMetaFileBitsEx(uint cbBuffer, byte[] lpData);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int PlayMetaFile(IntPtr hdc, IntPtr hmf);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteMetaFile(IntPtr hmf);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CreateCompatibleDC(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteDC(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CreateDIBSection(IntPtr hdc, ref BITMAPINFOHEADER pbmi, uint usage, out IntPtr ppvBits, IntPtr hSection, uint offset);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr SelectObject(IntPtr hdc, IntPtr h);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteObject(IntPtr h);
    [DllImport("user32.dll", SetLastError = true)] static extern int FillRect(IntPtr hdc, ref RECT lprc, IntPtr hbr);
    [DllImport("gdi32.dll")] static extern IntPtr GetStockObject(int i);
    [DllImport("gdi32.dll")] static extern bool GdiFlush();
    [DllImport("gdi32.dll", SetLastError = true)] static extern int SetMapMode(IntPtr hdc, int mode);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetWindowExtEx(IntPtr hdc, int x, int y, out POINT old);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetWindowOrgEx(IntPtr hdc, int x, int y, out POINT old);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetViewportExtEx(IntPtr hdc, int x, int y, out POINT old);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetViewportOrgEx(IntPtr hdc, int x, int y, out POINT old);

    public static string LastStatus = "";

    static void Check(bool ok, string what) { if (!ok) throw new Exception(what + " failed, GetLastWin32Error=" + Marshal.GetLastWin32Error()); }

    public static byte[] Run(byte[] wmf, int width, int height, int winWidth, int winHeight)
    {
        int off = 0;
        if (wmf.Length >= 22 && wmf[0] == 0xD7 && wmf[1] == 0xCD && wmf[2] == 0xC6 && wmf[3] == 0x9A) off = 22;
        byte[] bits = new byte[wmf.Length - off];
        Array.Copy(wmf, off, bits, 0, bits.Length);
        IntPtr hmf = SetMetaFileBitsEx((uint)bits.Length, bits);
        if (hmf == IntPtr.Zero) throw new Exception("SetMetaFileBitsEx failed " + Marshal.GetLastWin32Error());

        IntPtr screen = CreateCompatibleDC(IntPtr.Zero);
        if (screen == IntPtr.Zero) throw new Exception("CreateCompatibleDC failed " + Marshal.GetLastWin32Error());
        BITMAPINFOHEADER bi = new BITMAPINFOHEADER();
        bi.biSize = 40; bi.biWidth = width; bi.biHeight = -height; bi.biPlanes = 1; bi.biBitCount = 32; bi.biCompression = 0;
        IntPtr bitsPtr;
        IntPtr dib = CreateDIBSection(screen, ref bi, 0, out bitsPtr, IntPtr.Zero, 0);
        if (dib == IntPtr.Zero) throw new Exception("CreateDIBSection failed " + Marshal.GetLastWin32Error());
        IntPtr old = SelectObject(screen, dib);
        Check(old != IntPtr.Zero && old != (IntPtr)(-1), "SelectObject(DIB)");

        RECT all; all.left = 0; all.top = 0; all.right = width; all.bottom = height;
        if (FillRect(screen, ref all, GetStockObject(0)) == 0) throw new Exception("FillRect(white) failed " + Marshal.GetLastWin32Error());

        POINT oldPt;
        int prevMode = SetMapMode(screen, 8); // MM_ANISOTROPIC
        if (prevMode == 0) throw new Exception("SetMapMode failed " + Marshal.GetLastWin32Error());
        Check(SetWindowExtEx(screen, winWidth, winHeight, out oldPt), "SetWindowExtEx(target)");
        Check(SetWindowOrgEx(screen, 0, 0, out oldPt), "SetWindowOrgEx(target)");
        Check(SetViewportExtEx(screen, width, height, out oldPt), "SetViewportExtEx(target)");
        Check(SetViewportOrgEx(screen, 0, 0, out oldPt), "SetViewportOrgEx(target)");

        int ok = PlayMetaFile(screen, hmf);
        int err = Marshal.GetLastWin32Error();
        LastStatus = "PlayMetaFile=" + ok + " GetLastWin32Error=" + err + " playOffset=" + off;

        byte[] copy = new byte[width * height * 4];
        GdiFlush(); // CR-026: bits must not be read before the GDI batch is flushed
        Marshal.Copy(bitsPtr, copy, 0, copy.Length);

        SelectObject(screen, old);
        DeleteObject(dib);
        DeleteDC(screen);
        DeleteMetaFile(hmf);
        if (ok == 0) throw new Exception("PlayMetaFile returned 0, GetLastWin32Error=" + err);
        return copy;
    }
}
"@

$resolved = (Resolve-Path -LiteralPath $Source).Path
$bytes = [System.IO.File]::ReadAllBytes($resolved)
$bgra = [GdiPlayWmf]::Run($bytes, $Width, $Height, $WindowWidth, $WindowHeight)
$bmp = [System.Drawing.Bitmap]::new($Width, $Height, [System.Drawing.Imaging.PixelFormat]::Format32bppRgb)
$data = $bmp.LockBits([System.Drawing.Rectangle]::new(0, 0, $Width, $Height), [System.Drawing.Imaging.ImageLockMode]::WriteOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppRgb)
[System.Runtime.InteropServices.Marshal]::Copy($bgra, 0, $data.Scan0, $bgra.Length)
$bmp.UnlockBits($data)
$outPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
$parent = [System.IO.Path]::GetDirectoryName($outPath)
if ($parent -and -not [System.IO.Directory]::Exists($parent)) { [System.IO.Directory]::CreateDirectory($parent) | Out-Null }
$bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
"$([GdiPlayWmf]::LastStatus) source=$resolved viewport=${Width}x${Height} window=${WindowWidth}x${WindowHeight} output=$outPath"
