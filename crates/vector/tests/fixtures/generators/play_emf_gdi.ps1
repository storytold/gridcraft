<#
.SYNOPSIS
    Play an EMF through Windows GDI (PlayEnhMetaFile into a DIB section) and
    save PNG. Independent reference harness for GC-EMF-004A text fixtures:
    shares no code with craft-metafile.

.PARAMETER Source
    EMF file.
.PARAMETER Output
    PNG path.
.PARAMETER Width
    Target width in pixels.
.PARAMETER Height
    Target height in pixels.
#>
param(
    [Parameter(Mandatory = $true)][string]$Source,
    [Parameter(Mandatory = $true)][string]$Output,
    [int]$Width = 640,
    [int]$Height = 512
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class GdiPlayEmf
{
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int left, top, right, bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct BITMAPINFOHEADER
    {
        public uint biSize; public int biWidth; public int biHeight; public ushort biPlanes; public ushort biBitCount;
        public uint biCompression; public uint biSizeImage; public int biXPelsPerMeter; public int biYPelsPerMeter;
        public uint biClrUsed; public uint biClrImportant;
    }

    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr SetEnhMetaFileBits(uint cbBuffer, byte[] lpData);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool PlayEnhMetaFile(IntPtr hdc, IntPtr hemf, ref RECT rect);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteEnhMetaFile(IntPtr hemf);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CreateCompatibleDC(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteDC(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CreateDIBSection(IntPtr hdc, ref BITMAPINFOHEADER pbmi, uint usage, out IntPtr ppvBits, IntPtr hSection, uint offset);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr SelectObject(IntPtr hdc, IntPtr h);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteObject(IntPtr h);
    [DllImport("user32.dll", SetLastError = true)] static extern int FillRect(IntPtr hdc, ref RECT lprc, IntPtr hbr);
    [DllImport("gdi32.dll")] static extern IntPtr GetStockObject(int i);
    [DllImport("gdi32.dll")] static extern bool GdiFlush();

    public static string LastStatus = "";

    public static byte[] Run(byte[] emf, int width, int height)
    {
        IntPtr hemf = SetEnhMetaFileBits((uint)emf.Length, emf);
        if (hemf == IntPtr.Zero) throw new Exception("SetEnhMetaFileBitsEx failed " + Marshal.GetLastWin32Error());
        IntPtr screen = CreateCompatibleDC(IntPtr.Zero);
        if (screen == IntPtr.Zero) throw new Exception("CreateCompatibleDC failed " + Marshal.GetLastWin32Error());
        BITMAPINFOHEADER bi = new BITMAPINFOHEADER();
        bi.biSize = 40; bi.biWidth = width; bi.biHeight = -height; bi.biPlanes = 1; bi.biBitCount = 32; bi.biCompression = 0;
        IntPtr bitsPtr;
        IntPtr dib = CreateDIBSection(screen, ref bi, 0, out bitsPtr, IntPtr.Zero, 0);
        if (dib == IntPtr.Zero) throw new Exception("CreateDIBSection failed " + Marshal.GetLastWin32Error());
        IntPtr old = SelectObject(screen, dib);
        RECT all; all.left = 0; all.top = 0; all.right = width; all.bottom = height;
        if (FillRect(screen, ref all, GetStockObject(0)) == 0) throw new Exception("FillRect(white) failed");
        bool ok = PlayEnhMetaFile(screen, hemf, ref all);
        int err = Marshal.GetLastWin32Error();
        LastStatus = "PlayEnhMetaFile=" + ok + " GetLastWin32Error=" + err;
        byte[] copy = new byte[width * height * 4];
        GdiFlush(); // CR-026: bits must not be read before the GDI batch is flushed
        Marshal.Copy(bitsPtr, copy, 0, copy.Length);
        SelectObject(screen, old);
        DeleteObject(dib);
        DeleteDC(screen);
        DeleteEnhMetaFile(hemf);
        if (!ok) throw new Exception("PlayEnhMetaFile returned false, GetLastWin32Error=" + err);
        return copy;
    }
}
"@

$resolved = (Resolve-Path -LiteralPath $Source).Path
$bytes = [System.IO.File]::ReadAllBytes($resolved)
$bgra = [GdiPlayEmf]::Run($bytes, $Width, $Height)
$bmp = [System.Drawing.Bitmap]::new($Width, $Height, [System.Drawing.Imaging.PixelFormat]::Format32bppRgb)
$data = $bmp.LockBits([System.Drawing.Rectangle]::new(0, 0, $Width, $Height), [System.Drawing.Imaging.ImageLockMode]::WriteOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppRgb)
[System.Runtime.InteropServices.Marshal]::Copy($bgra, 0, $data.Scan0, $bgra.Length)
$bmp.UnlockBits($data)
$outPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
$parent = [System.IO.Path]::GetDirectoryName($outPath)
if ($parent -and -not [System.IO.Directory]::Exists($parent)) { [System.IO.Directory]::CreateDirectory($parent) | Out-Null }
$bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
"$([GdiPlayEmf]::LastStatus) source=$resolved viewport=${Width}x${Height} output=$outPath"
