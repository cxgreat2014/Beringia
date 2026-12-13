// SPDX-License-Identifier: GPL-2.0-only
// shots.cs: the Windows capture's screenshots (tools/debug/boot-visual.ps1) as lossless PNGs and the directory's
// frames.tsv, by the rules of tools/viewer/shots.c (the format in full: tools/debug/shots.py). The PNG is 8-bit RGBA, not
// interlaced, filter 0 on every row; a pixel's B, G, R, A bytes are reordered to R, G, B, A and otherwise kept, alpha
// included. A frame with the pixels and size of the one before is a "=prev" line in frames.tsv and no file. A file is
// never written over: a frame whose name exists is refused (an IOException), as is a write that fails, with nothing
// left of it. frames.tsv is ASCII with LF line ends and no byte-order mark. Windows PowerShell 5.1 compiles it:
//   Add-Type -Path shots.cs -ReferencedAssemblies System.Drawing
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;

namespace Beringia {
public class Shots {
    public const string Tsv = "frames.tsv";
    public const string Prev = "=prev";
    static readonly Encoding Text = new UTF8Encoding(false);   // the lines are ASCII; no byte-order mark
    readonly string dir, tsv;
    string lastSha;
    int lastW, lastH;

    // dir's frames.tsv, made with the header when missing or empty. clock: guest_ms or epoch_ms.
    public Shots(string dir, string clock) {
        if (clock != "guest_ms" && clock != "epoch_ms")
            throw new ArgumentException("clock " + clock + ", want guest_ms or epoch_ms");
        this.dir = dir;
        tsv = Path.Combine(dir, Tsv);
        if (!File.Exists(tsv) || new FileInfo(tsv).Length == 0)
            Append(clock + "\tfile\tsha256\twidth\theight\n");
    }

    void Append(string line) {
        byte[] b = Text.GetBytes(line);
        using (FileStream f = new FileStream(tsv, FileMode.Append, FileAccess.Write, FileShare.Read))
            f.Write(b, 0, b.Length);
    }

    // A bitmap's pixels, read as 32-bpp ARGB (B, G, R, A in memory), rows top-down. Returns the file column: name or
    // =prev.
    public string Frame(long time, string name, Bitmap bmp) {
        int w = bmp.Width, h = bmp.Height;
        byte[] px = new byte[w * h * 4];
        BitmapData d = bmp.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        try {
            for (int y = 0; y < h; y++)     // Scan0 is the top row; Stride is negative for bottom-up storage
                Marshal.Copy(new IntPtr(d.Scan0.ToInt64() + (long)y * d.Stride), px, y * w * 4, w * 4);
        } finally {
            bmp.UnlockBits(d);
        }
        return Frame(time, name, px, w, h, w * 4);
    }

    // B, G, R, A bytes, rows top-down stride apart. The frame at time (the clock's ms): a PNG and its line, or the line
    // alone when its pixels and size are the last recorded frame's. Returns the file column: name or =prev. An
    // IOException when name exists (an earlier line may name it) or the frame cannot be written: no line, no file.
    public string Frame(long time, string name, byte[] bgra, int width, int height, int stride) {
        if (string.IsNullOrEmpty(name) || name == Prev || name.IndexOfAny(new char[] { '/', '\\', '\t', '\n', '\r' }) >= 0)
            throw new ArgumentException("bad file name " + name);
        byte[] rgba = Rgba(bgra, width, height, stride);
        string sha = Sha256Hex(rgba);
        bool repeat = lastSha != null && sha == lastSha && width == lastW && height == lastH;
        string column = repeat ? Prev : name;
        string path = Path.Combine(dir, name);
        if (!repeat) {
            if (File.Exists(path) || Directory.Exists(path))
                throw new IOException(path + " exists: a frame's file is never written over (an earlier line may " +
                                      "name it)");
            WritePng(path, rgba, width, height);
        }
        try {
            Append(string.Format(CultureInfo.InvariantCulture, "{0}\t{1}\t{2}\t{3}\t{4}\n", time, column, sha, width,
                                 height));
        } catch {
            if (!repeat)
                File.Delete(path);              // no line, no file
            throw;
        }
        lastSha = sha;
        lastW = width;
        lastH = height;
        return column;
    }

    // R, G, B, A bytes, rows top-down, no padding.
    public static byte[] Rgba(byte[] bgra, int width, int height, int stride) {
        if (width < 1 || height < 1 || stride < width * 4 || bgra.Length < (long)stride * (height - 1) + width * 4)
            throw new ArgumentException("bad geometry " + width + "x" + height + " stride " + stride);
        byte[] o = new byte[width * height * 4];
        for (int y = 0, k = 0; y < height; y++) {
            for (int i = y * stride, end = i + width * 4; i < end; i += 4, k += 4) {
                o[k] = bgra[i + 2];
                o[k + 1] = bgra[i + 1];
                o[k + 2] = bgra[i];
                o[k + 3] = bgra[i + 3];
            }
        }
        return o;
    }

    public static string Sha256Hex(byte[] data) {
        using (SHA256 s = SHA256.Create()) {
            StringBuilder b = new StringBuilder(64);
            foreach (byte x in s.ComputeHash(data))
                b.Append(x.ToString("x2", CultureInfo.InvariantCulture));
            return b.ToString();
        }
    }

    // The whole file, or none: path.tmp, then renamed to path, which must not exist. Nothing is left of a write that
    // fails, the temporary file included.
    public static void WritePng(string path, byte[] rgba, int width, int height) {
        string tmp = path + ".tmp";
        try {
            File.WriteAllBytes(tmp, Png(rgba, width, height));
            File.Move(tmp, path);
        } catch {
            try { File.Delete(tmp); } catch { }
            throw;
        }
    }

    public static byte[] Png(byte[] rgba, int width, int height) {
        int row = width * 4;
        byte[] raw = new byte[(row + 1) * height];      // each row: filter 0, then its bytes
        for (int y = 0; y < height; y++)
            Buffer.BlockCopy(rgba, y * row, raw, y * (row + 1) + 1, row);
        MemoryStream z = new MemoryStream();
        z.WriteByte(0x78);                              // zlib: deflate, 32 KiB window
        z.WriteByte(0x9c);
        using (DeflateStream d = new DeflateStream(z, CompressionLevel.Optimal, true))
            d.Write(raw, 0, raw.Length);
        uint adler = Adler32(raw);
        z.WriteByte((byte)(adler >> 24));
        z.WriteByte((byte)(adler >> 16));
        z.WriteByte((byte)(adler >> 8));
        z.WriteByte((byte)adler);
        byte[] ihdr = new byte[13];
        Be32(ihdr, 0, (uint)width);
        Be32(ihdr, 4, (uint)height);
        ihdr[8] = 8;                                    // bit depth
        ihdr[9] = 6;                                    // RGBA; compression, filter, interlace 0
        MemoryStream png = new MemoryStream();
        png.Write(new byte[] { 0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a }, 0, 8);
        Chunk(png, "IHDR", ihdr);
        Chunk(png, "IDAT", z.ToArray());
        Chunk(png, "IEND", new byte[0]);
        return png.ToArray();
    }

    static void Be32(byte[] b, int at, uint v) {
        b[at] = (byte)(v >> 24);
        b[at + 1] = (byte)(v >> 16);
        b[at + 2] = (byte)(v >> 8);
        b[at + 3] = (byte)v;
    }

    static void Chunk(Stream s, string type, byte[] data) {
        byte[] head = new byte[8];
        Be32(head, 0, (uint)data.Length);
        Encoding.ASCII.GetBytes(type, 0, 4, head, 4);
        uint crc = Crc32(Crc32(0xffffffffu, head, 4, 4), data, 0, data.Length) ^ 0xffffffffu;
        byte[] tail = new byte[4];
        Be32(tail, 0, crc);
        s.Write(head, 0, 8);
        s.Write(data, 0, data.Length);
        s.Write(tail, 0, 4);
    }

    static uint[] crcTable;

    static uint Crc32(uint c, byte[] b, int at, int n) {
        if (crcTable == null) {
            uint[] t = new uint[256];
            for (uint i = 0; i < 256; i++) {
                uint k = i;
                for (int j = 0; j < 8; j++)
                    k = (k & 1) != 0 ? 0xedb88320u ^ (k >> 1) : k >> 1;
                t[i] = k;
            }
            crcTable = t;
        }
        for (int i = at; i < at + n; i++)
            c = crcTable[(c ^ b[i]) & 0xff] ^ (c >> 8);
        return c;
    }

    static uint Adler32(byte[] b) {
        uint a = 1, s = 0;
        for (int i = 0; i < b.Length;) {
            int end = Math.Min(b.Length, i + 5552);     // the most bytes before s can overflow
            for (; i < end; i++) {
                a += b[i];
                s += a;
            }
            a %= 65521;
            s %= 65521;
        }
        return s << 16 | a;
    }
}
}
