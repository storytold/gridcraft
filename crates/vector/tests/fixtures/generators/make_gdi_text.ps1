<#
.SYNOPSIS
    Generate the GC-EMF-004A text fixtures with the stock Windows GDI API.

.DESCRIPTION
    Each file is recorded by CreateEnhMetaFileW (EMF) or CreateMetaFileW (WMF)
    on this machine; no record bytes are hand-written. Common coordinate
    system: MM_ANISOTROPIC, window origin (0,0), window extent 1000x800.
    Fonts are created with CreateFontIndirectW (LOGFONTW); every API return
    value is checked and GDI objects are deleted after Close*MetaFile.

    Cases (see TEXT_ARCHITECTURE.md for the records each one actually
    produces, verified with the record dumps):
      text_latin.emf          Latin TextOutW + ExtTextOutW, Arial
      text_cyrillic.emf       RUSSIAN_CHARSET Arial / Times New Roman
      text_engineering.emf    Ø, ±, √, ≈, Greek, Consolas + Arial
      text_styles.emf         bold / italic / bold-italic, sizes -28/-48/-96/+60
      text_align.emf          TA_LEFT/CENTER/RIGHT, TOP/BASELINE/BOTTOM
      text_rotated.emf        escapement 900 (90 deg) and -450 (diagonal)
      text_background.emf     OPAQUE (ERO yellow rect) and TRANSPARENT backgrounds
      text_advances.emf       explicit dx arrays, incl. ETO_PDY
      text_clipped.emf        IntersectClipRect + ETO_CLIPPED rectangle
      text_poly.emf           PolyTextOutW (EMR_POLYTEXTOUTW)
      text_cyrillic.wmf       standard WMF, RUSSIAN_CHARSET, TextOutW + ExtTextOutW dx
      text_width.emf          LOGFONT width 0/20/36 at height -48 (004B metrics probe)

    Provenance: our own work, generated 2026-12-10 by this script on Windows.
    Licence MIT OR Apache-2.0. No font files are committed; the fixtures name
    system fonts (Arial, Times New Roman, Consolas) the way Excel files do.

.PARAMETER OutDir
    Directory the .emf/.wmf files are written to (default: fixtures dir).
#>
param(
    [string]$OutDir = (Split-Path -Parent $PSScriptRoot)
)

$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class GdiMakeText
{
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int x, y; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int left, top, right, bottom; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct LOGFONTW
    {
        public int lfHeight, lfWidth, lfEscapement, lfOrientation, lfWeight;
        public byte lfItalic, lfUnderline, lfStrikeOut, lfCharSet;
        public byte lfOutPrecision, lfClipPrecision, lfQuality, lfPitchAndFamily;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 32)] public char[] lfFaceName;
    }
    // wingdi.h tagPOLYTEXTW: x, y, n, lpstr, uiFlags, rcl, pdx.
    [StructLayout(LayoutKind.Sequential)]
    public struct POLYTEXTW
    {
        public int x, y;
        public uint n;
        public IntPtr lpstr;
        public uint uiFlags;
        public RECT rcl;
        public IntPtr pdx;
    }

    const int MM_ANISOTROPIC = 8;
    const int TRANSPARENT = 1, OPAQUE = 2;
    const uint TA_LEFT = 0, TA_RIGHT = 2, TA_CENTER = 6, TA_TOP = 0, TA_BASELINE = 24, TA_BOTTOM = 8;
    const uint ETO_OPAQUE = 2, ETO_CLIPPED = 4, ETO_PDY = 0x2000;
    const byte RUSSIAN = 204, DEFAULT_CS = 1, ANSI_CS = 0;
    const int PS_SOLID = 0;

    [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateEnhMetaFileW(IntPtr hdcRef, string file, IntPtr bounds, string desc);
    [DllImport("user32.dll", SetLastError = true)] static extern IntPtr GetDC(IntPtr hdc);
    [DllImport("user32.dll", SetLastError = true)] static extern int ReleaseDC(IntPtr hdc, IntPtr dc);
    [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateMetaFileW(string file);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int SetMapMode(IntPtr hdc, int mode);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetWindowOrgEx(IntPtr hdc, int x, int y, out POINT old);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetWindowExtEx(IntPtr hdc, int x, int y, out POINT old);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetViewportOrgEx(IntPtr hdc, int x, int y, out POINT old);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool SetViewportExtEx(IntPtr hdc, int x, int y, out POINT old);
    [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr CreateFontIndirectW(ref LOGFONTW lf);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CreatePen(int style, int width, uint color);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CreateSolidBrush(uint color);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr SelectObject(IntPtr hdc, IntPtr obj);
    [DllImport("gdi32.dll")] static extern IntPtr GetStockObject(int id);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool Rectangle(IntPtr hdc, int l, int t, int r, int b);
    [DllImport("gdi32.dll", SetLastError = true)] static extern uint SetTextColor(IntPtr hdc, uint color);
    [DllImport("gdi32.dll", SetLastError = true)] static extern uint SetBkColor(IntPtr hdc, uint color);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int SetBkMode(IntPtr hdc, int mode);
    [DllImport("gdi32.dll", SetLastError = true)] static extern uint SetTextAlign(IntPtr hdc, uint align);
    [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool TextOutW(IntPtr hdc, int x, int y, string text, int len);
    [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool ExtTextOutW(IntPtr hdc, int x, int y, uint opts, IntPtr rect, string text, int len, int[] dx);
    [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool PolyTextOutW(IntPtr hdc, POLYTEXTW[] pts, uint count);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int SaveDC(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool RestoreDC(IntPtr hdc, int saved);
    [DllImport("gdi32.dll", SetLastError = true)] static extern int IntersectClipRect(IntPtr hdc, int l, int t, int r, int b);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CloseEnhMetaFile(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern uint GetEnhMetaFileBits(IntPtr hemf, uint size, byte[] data);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteEnhMetaFile(IntPtr hemf);
    [DllImport("gdi32.dll", SetLastError = true)] static extern IntPtr CloseMetaFile(IntPtr hdc);
    [DllImport("gdi32.dll", SetLastError = true)] static extern uint GetMetaFileBitsEx(IntPtr hmf, uint size, byte[] data);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteMetaFile(IntPtr hmf);
    [DllImport("gdi32.dll", SetLastError = true)] static extern bool DeleteObject(IntPtr obj);

    static uint Rgb(int r, int g, int b) { return (uint)(r | (g << 8) | (b << 16)); }
    static void Check(bool ok, string what) { if (!ok) throw new Exception(what + " failed, GetLastWin32Error=" + Marshal.GetLastWin32Error()); }
    static void CheckObj(IntPtr h, string what) { if (h == IntPtr.Zero || h == (IntPtr)(-1)) throw new Exception(what + " failed, GetLastWin32Error=" + Marshal.GetLastWin32Error()); }
    static void CheckColor(uint prev, string what) { if (prev == 0xFFFFFFFF) throw new Exception(what + " failed, GetLastWin32Error=" + Marshal.GetLastWin32Error()); }

    static LOGFONTW Font(string family, int height, int width, int escapement, int weight, bool italic, bool underline, byte charset)
    {
        LOGFONTW lf = new LOGFONTW();
        lf.lfHeight = height; lf.lfWidth = width; lf.lfEscapement = escapement; lf.lfOrientation = escapement;
        lf.lfWeight = weight; lf.lfItalic = italic ? (byte)1 : (byte)0; lf.lfUnderline = underline ? (byte)1 : (byte)0;
        lf.lfStrikeOut = 0; lf.lfCharSet = charset;
        lf.lfOutPrecision = 0; lf.lfClipPrecision = 0; lf.lfQuality = 0; lf.lfPitchAndFamily = 0;
        lf.lfFaceName = new char[32];
        for (int i = 0; i < family.Length && i < 31; i++) lf.lfFaceName[i] = family[i];
        return lf;
    }
    static IntPtr MakeFont(List<IntPtr> owned, LOGFONTW lf) { IntPtr h = CreateFontIndirectW(ref lf); CheckObj(h, "CreateFontIndirectW"); owned.Add(h); return h; }
    static void Select(IntPtr dc, IntPtr obj) { IntPtr prev = SelectObject(dc, obj); if (prev == IntPtr.Zero || prev == (IntPtr)(-1)) throw new Exception("SelectObject failed, GetLastWin32Error=" + Marshal.GetLastWin32Error()); }
    static void TextColor(IntPtr dc, uint c) { CheckColor(SetTextColor(dc, c), "SetTextColor"); }
    static void Bk(IntPtr dc, int mode, uint color) { if (SetBkMode(dc, mode) == 0) throw new Exception("SetBkMode failed"); CheckColor(SetBkColor(dc, color), "SetBkColor"); }
    static void Align(IntPtr dc, uint a) { CheckColor(SetTextAlign(dc, a), "SetTextAlign"); }
    static void Out(IntPtr dc, int x, int y, string s) { if (!TextOutW(dc, x, y, s, s.Length)) throw new Exception("TextOutW failed at (" + x + "," + y + ") '" + s + "', GetLastWin32Error=" + Marshal.GetLastWin32Error()); }
    static void Ext(IntPtr dc, int x, int y, uint opts, RECT? rect, string s, int[] dx)
    {
        IntPtr rp = IntPtr.Zero;
        if (rect.HasValue) { rp = Marshal.AllocHGlobal(Marshal.SizeOf(typeof(RECT))); Marshal.StructureToPtr(rect.Value, rp, false); }
        try { Check(ExtTextOutW(dc, x, y, opts, rp, s, s.Length, dx), "ExtTextOutW"); }
        finally { if (rp != IntPtr.Zero) Marshal.FreeHGlobal(rp); }
    }
    static RECT R(int l, int t, int r, int b) { RECT v = new RECT(); v.left = l; v.top = t; v.right = r; v.bottom = b; return v; }

    static byte[] Record(bool enh, Action<IntPtr, List<IntPtr>> draw)
    {
        IntPtr bounds = Marshal.AllocHGlobal(Marshal.SizeOf(typeof(RECT)));
        Marshal.StructureToPtr(R(0, 0, 1000, 800), bounds, false);
        // A real reference DC matters for EMF: the header frame (0.01mm units) is derived
        // from it, and PlayEnhMetaFile maps that frame onto the target. With a null DC the
        // frame came out 10mm wide and playback shrank the picture to a sliver.
        IntPtr refDc = enh ? GetDC(IntPtr.Zero) : IntPtr.Zero;
        // Null bounds: GDI computes the frame from the drawing commands. Passing an explicit
        // (0,0,1000,800) rect wrote rclFrame=(1000,800) in 0.01mm and playback shrank to a strip.
        IntPtr dc = enh ? CreateEnhMetaFileW(refDc, null, IntPtr.Zero, null) : CreateMetaFileW(null);
        if (enh) ReleaseDC(IntPtr.Zero, refDc);
        Marshal.FreeHGlobal(bounds);
        CheckObj(dc, enh ? "CreateEnhMetaFileW" : "CreateMetaFileW");
        List<IntPtr> owned = new List<IntPtr>();
        try {
            if (SetMapMode(dc, MM_ANISOTROPIC) == 0) throw new Exception("SetMapMode failed");
            POINT oldPt;
            Check(SetWindowOrgEx(dc, 0, 0, out oldPt), "SetWindowOrgEx");
            Check(SetWindowExtEx(dc, 1000, 800, out oldPt), "SetWindowExtEx");
            if (enh) {
                // 1:1 device mapping, so the header bounds/frame describe the 1000x800 page
                // and PlayEnhMetaFile scales the whole frame onto the target rect.
                Check(SetViewportOrgEx(dc, 0, 0, out oldPt), "SetViewportOrgEx");
                Check(SetViewportExtEx(dc, 1000, 800, out oldPt), "SetViewportExtEx");
            }
            // Frame border so playback geometry is obvious in the references.
            IntPtr pen = CreatePen(PS_SOLID, 4, Rgb(0, 0, 0)); CheckObj(pen, "CreatePen"); owned.Add(pen);
            IntPtr hollow = CreateSolidBrush(Rgb(255, 255, 255)); CheckObj(hollow, "CreateSolidBrush"); owned.Add(hollow);
            Select(dc, pen); Select(dc, hollow);
            Check(Rectangle(dc, 20, 20, 980, 780), "Rectangle(border)");
            draw(dc, owned);
            Select(dc, GetStockObject(7)); Select(dc, GetStockObject(0)); // stock black pen, white brush
        } catch {
            if (enh) CloseEnhMetaFile(dc); else CloseMetaFile(dc);
            foreach (IntPtr o in owned) DeleteObject(o);
            throw;
        }
        if (enh) {
            IntPtr hemf = CloseEnhMetaFile(dc);
            if (hemf == IntPtr.Zero) throw new Exception("CloseEnhMetaFile failed, GetLastWin32Error=" + Marshal.GetLastWin32Error());
            uint size = GetEnhMetaFileBits(hemf, 0, null);
            if (size == 0) { DeleteEnhMetaFile(hemf); throw new Exception("GetEnhMetaFileBits(size) failed"); }
            byte[] bits = new byte[size];
            uint got = GetEnhMetaFileBits(hemf, size, bits);
            bool okDel = DeleteEnhMetaFile(hemf);
            foreach (IntPtr o in owned) DeleteObject(o);
            if (got != size) throw new Exception("GetEnhMetaFileBits returned " + got + ", expected " + size);
            if (!okDel) throw new Exception("DeleteEnhMetaFile failed");
            return bits;
        } else {
            IntPtr hmf = CloseMetaFile(dc);
            if (hmf == IntPtr.Zero) throw new Exception("CloseMetaFile failed, GetLastWin32Error=" + Marshal.GetLastWin32Error());
            uint size = GetMetaFileBitsEx(hmf, 0, null);
            if (size == 0) { DeleteMetaFile(hmf); throw new Exception("GetMetaFileBitsEx(size) failed"); }
            byte[] bits = new byte[size];
            uint got = GetMetaFileBitsEx(hmf, size, bits);
            bool okDel = DeleteMetaFile(hmf);
            foreach (IntPtr o in owned) DeleteObject(o);
            if (got != size) throw new Exception("GetMetaFileBitsEx returned " + got + ", expected " + size);
            if (!okDel) throw new Exception("DeleteMetaFile failed");
            return bits;
        }
    }

    public static byte[] Latin() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -48, 0, 0, 400, false, false, DEFAULT_CS)));
        Out(dc, 80, 120, "Hello, metafile!");
        Ext(dc, 80, 220, 0, null, "The quick brown fox 12345.", null);
    }); }

    public static byte[] Cyrillic() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -48, 0, 0, 400, false, false, RUSSIAN)));
        Out(dc, 80, 120, "Привет, мир!");
        Select(dc, MakeFont(owned, Font("Times New Roman", -36, 0, 0, 400, false, false, RUSSIAN)));
        Ext(dc, 80, 220, 0, null, "Съешь же ещё этих мягких французских булок.", null);
    }); }

    public static byte[] Engineering() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(10, 60, 140));
        Select(dc, MakeFont(owned, Font("Arial", -44, 0, 0, 400, false, false, RUSSIAN)));
        Out(dc, 80, 120, "Диаметр Ø50 мм, допуск ±0.5");
        TextColor(dc, Rgb(140, 40, 40));
        Select(dc, MakeFont(owned, Font("Consolas", -40, 0, 0, 400, false, false, DEFAULT_CS)));
        Out(dc, 80, 220, "sqrt(2) ≈ 1.414; α β γ Ω");
    }); }

    public static byte[] Styles() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_BASELINE); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -48, 0, 0, 700, false, false, DEFAULT_CS))); Out(dc, 80, 150, "Bold Пример");
        Select(dc, MakeFont(owned, Font("Arial", -48, 0, 0, 400, true, false, DEFAULT_CS))); Out(dc, 80, 260, "Italic Пример");
        Select(dc, MakeFont(owned, Font("Arial", -48, 0, 0, 700, true, true, DEFAULT_CS))); Out(dc, 80, 370, "BoldItalicUnder");
        // Heights below about -26 logical units fail in this enh DC (probed: -16..-24 fail
        // TextOutW with GLE 0, -28 works), so the small case uses -28.
        Select(dc, MakeFont(owned, Font("Arial", -28, 0, 0, 400, false, false, DEFAULT_CS))); Out(dc, 80, 440, "Small 28");
        Select(dc, MakeFont(owned, Font("Arial", -96, 0, 0, 400, false, false, DEFAULT_CS))); Out(dc, 80, 580, "Large 96");
        Select(dc, MakeFont(owned, Font("Arial", 60, 0, 0, 400, false, false, DEFAULT_CS))); Out(dc, 80, 700, "CellHeight60");
    }); }

    public static byte[] AlignCases() { return Record(true, (dc, owned) => {
        Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -44, 0, 0, 400, false, false, DEFAULT_CS)));
        Align(dc, TA_LEFT | TA_TOP); Out(dc, 100, 120, "Left");
        Align(dc, TA_CENTER | TA_TOP); Out(dc, 500, 120, "Center");
        Align(dc, TA_RIGHT | TA_TOP); Out(dc, 900, 120, "Right");
        Align(dc, TA_LEFT | TA_BASELINE); Out(dc, 100, 300, "Baseline");
        Align(dc, TA_LEFT | TA_BOTTOM); Out(dc, 100, 420, "Bottom");
        Align(dc, TA_LEFT | TA_TOP); Out(dc, 100, 540, "Top");
    }); }

    public static byte[] Rotated() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -44, 0, 900, 400, false, false, DEFAULT_CS)));
        Out(dc, 220, 640, "Vertical 90");
        Select(dc, MakeFont(owned, Font("Arial", -44, 0, -450, 400, false, false, DEFAULT_CS)));
        Out(dc, 420, 560, "Diagonal -45");
        Select(dc, MakeFont(owned, Font("Arial", -44, 0, 1800, 400, false, false, DEFAULT_CS)));
        Out(dc, 700, 200, "Upside down");
    }); }

    public static byte[] Background() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -44, 0, 0, 400, false, false, DEFAULT_CS)));
        Bk(dc, OPAQUE, Rgb(255, 235, 150));
        Ext(dc, 80, 100, ETO_OPAQUE, R(80, 100, 620, 170), "Opaque background", null);
        Bk(dc, TRANSPARENT, Rgb(255, 235, 150));
        Ext(dc, 80, 240, 0, null, "Transparent background", null);
    }); }

    public static byte[] Advances() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -44, 0, 0, 400, false, false, DEFAULT_CS)));
        string s = "SpacedOut";
        int[] dx = new int[s.Length];
        for (int i = 0; i < dx.Length; i++) dx[i] = 34 + i * 9;
        Ext(dc, 80, 120, 0, null, s, dx);
        // ETO_PDY: dx array holds (dx, dy) pairs; dy = 0 keeps the baseline straight.
        string t = "PDYpairs";
        int[] pdy = new int[t.Length * 2];
        for (int i = 0; i < t.Length; i++) { pdy[i * 2] = 48; pdy[i * 2 + 1] = 0; }
        Ext(dc, 80, 240, ETO_PDY, null, t, pdy);
    }); }

    public static byte[] Clipped() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(160, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -56, 0, 0, 400, false, false, DEFAULT_CS)));
        int saved = SaveDC(dc); if (saved == 0) throw new Exception("SaveDC failed");
        if (IntersectClipRect(dc, 100, 100, 500, 230) == 0) throw new Exception("IntersectClipRect failed");
        Ext(dc, 80, 130, ETO_CLIPPED, R(80, 130, 760, 210), "This text runs past the clip edge", null);
        Check(RestoreDC(dc, saved), "RestoreDC");
        Ext(dc, 80, 300, 0, null, "After restore", null);
    }); }

    public static byte[] Poly() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -44, 0, 0, 400, false, false, DEFAULT_CS)));
        string s1 = "Poly one", s2 = "Poly two";
        byte[] b1 = System.Text.Encoding.Unicode.GetBytes(s1);
        byte[] b2 = System.Text.Encoding.Unicode.GetBytes(s2);
        GCHandle h1 = GCHandle.Alloc(b1, GCHandleType.Pinned);
        GCHandle h2 = GCHandle.Alloc(b2, GCHandleType.Pinned);
        try {
            POLYTEXTW[] pts = new POLYTEXTW[2];
            pts[0] = new POLYTEXTW(); pts[0].x = 100; pts[0].y = 140; pts[0].n = (uint)s1.Length; pts[0].lpstr = h1.AddrOfPinnedObject();
            pts[1] = new POLYTEXTW(); pts[1].x = 100; pts[1].y = 260; pts[1].n = (uint)s2.Length; pts[1].lpstr = h2.AddrOfPinnedObject();
            Check(PolyTextOutW(dc, pts, 2), "PolyTextOutW");
        } finally { h1.Free(); h2.Free(); }
    }); }

    public static byte[] Width() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -48, 0, 0, 400, false, false, DEFAULT_CS))); Out(dc, 80, 120, "WidthTest");
        Select(dc, MakeFont(owned, Font("Arial", -48, 20, 0, 400, false, false, DEFAULT_CS))); Out(dc, 80, 220, "WidthTest");
        Select(dc, MakeFont(owned, Font("Arial", -48, 36, 0, 400, false, false, DEFAULT_CS))); Out(dc, 80, 320, "WidthTest");
    }); }

    public static byte[] Decor() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -52, 0, 0, 400, false, true, DEFAULT_CS)));
        Out(dc, 80, 140, "Underlined line");
        Select(dc, MakeFont(owned, Font("Arial", -52, 0, 0, 400, false, false, DEFAULT_CS)));
        Out(dc, 80, 260, "Strikeout line");
        // Strikeout via a font with strikeout set in LOGFONT (lfStrikeOut=1 by hand):
        LOGFONTW lf = Font("Arial", -52, 0, 0, 400, false, false, DEFAULT_CS); lf.lfStrikeOut = 1;
        Select(dc, MakeFont(owned, lf));
        Out(dc, 80, 380, "Struck through");
    }); }

    public static byte[] Mixed() { return Record(true, (dc, owned) => {
        // Order on purpose: red fill rect, then text over it, then a blue outline rect
        // over part of the text. A renderer that always draws text last fails this.
        IntPtr red = CreateSolidBrush(Rgb(200, 40, 40)); CheckObj(red, "CreateSolidBrush(red)"); owned.Add(red);
        IntPtr blackPen = CreatePen(PS_SOLID, 3, Rgb(0, 0, 0)); CheckObj(blackPen, "CreatePen(black)"); owned.Add(blackPen);
        IntPtr bluePen = CreatePen(PS_SOLID, 10, Rgb(30, 30, 200)); CheckObj(bluePen, "CreatePen(blue)"); owned.Add(bluePen);
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255));
        Select(dc, MakeFont(owned, Font("Arial", -64, 0, 0, 400, false, false, DEFAULT_CS)));
        Select(dc, red); Select(dc, blackPen);
        Check(Rectangle(dc, 60, 60, 940, 380), "Rectangle(red)");
        TextColor(dc, Rgb(0, 0, 0));
        Out(dc, 120, 180, "Middle");
        Select(dc, bluePen);
        Select(dc, GetStockObject(5)); // NULL_BRUSH (HOLLOW_BRUSH): outline only, no fill (CR-022)
        Check(Rectangle(dc, 300, 140, 700, 340), "Rectangle(blue outline over text)");
    }); }

    public static byte[] MissingGlyph() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -52, 0, 0, 400, false, false, DEFAULT_CS)));
        Out(dc, 80, 140, "A😀B");
        Out(dc, 80, 260, "漢字 test");
    }); }

    public static byte[] MissingFont() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("NoSuchFamilyXYZ123", -52, 0, 0, 400, false, false, DEFAULT_CS)));
        Out(dc, 80, 140, "Missing font text");
    }); }

    public static byte[] Combining() { return Record(true, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -52, 0, 0, 400, false, false, DEFAULT_CS)));
        Out(dc, 80, 140, "Café e\u0301 A\u030a");
        Out(dc, 80, 260, "Ångström ﬁle");
    }); }

    public static byte[] WmfCyrillic() { return Record(false, (dc, owned) => {
        Align(dc, TA_LEFT | TA_TOP); Bk(dc, TRANSPARENT, Rgb(255, 255, 255)); TextColor(dc, Rgb(0, 0, 0));
        Select(dc, MakeFont(owned, Font("Arial", -48, 0, 0, 400, false, false, RUSSIAN)));
        Out(dc, 80, 120, "Привет, мир!");
        string s = "Диаметр 50";
        int[] dx = new int[s.Length];
        for (int i = 0; i < dx.Length; i++) dx[i] = 30;
        Ext(dc, 80, 220, 0, null, s, dx);
    }); }
}
"@

function Write-Fixture([string]$Name, [byte[]]$Bytes) {
    $path = Join-Path $OutDir $Name
    [System.IO.File]::WriteAllBytes($path, $Bytes)
    $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    "{0} {1} bytes sha256={2}" -f $path, $Bytes.Length, $hash
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
foreach ($f in 'arial.ttf', 'times.ttf', 'consola.ttf') {
    $fp = Join-Path $env:WINDIR "Fonts\$f"
    if (Test-Path $fp) { $v = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($fp); "font $f version=$($v.FileVersion) desc=$($v.FileDescription)" }
}
Write-Fixture 'text_latin.emf' ([GdiMakeText]::Latin())
Write-Fixture 'text_cyrillic.emf' ([GdiMakeText]::Cyrillic())
Write-Fixture 'text_engineering.emf' ([GdiMakeText]::Engineering())
Write-Fixture 'text_styles.emf' ([GdiMakeText]::Styles())
Write-Fixture 'text_align.emf' ([GdiMakeText]::AlignCases())
Write-Fixture 'text_rotated.emf' ([GdiMakeText]::Rotated())
Write-Fixture 'text_background.emf' ([GdiMakeText]::Background())
Write-Fixture 'text_advances.emf' ([GdiMakeText]::Advances())
Write-Fixture 'text_clipped.emf' ([GdiMakeText]::Clipped())
Write-Fixture 'text_poly.emf' ([GdiMakeText]::Poly())
Write-Fixture 'text_width.emf' ([GdiMakeText]::Width())
Write-Fixture 'text_decor.emf' ([GdiMakeText]::Decor())
Write-Fixture 'text_mixed.emf' ([GdiMakeText]::Mixed())
Write-Fixture 'text_missing_glyph.emf' ([GdiMakeText]::MissingGlyph())
Write-Fixture 'text_missing_font.emf' ([GdiMakeText]::MissingFont())
Write-Fixture 'text_combining.emf' ([GdiMakeText]::Combining())
Write-Fixture 'text_cyrillic.wmf' ([GdiMakeText]::WmfCyrillic())
