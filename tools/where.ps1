# Finds the functions behind the addresses in a report about a crash.
#
#   tools\where.ps1 -Program rgit-x64.exe -Symbols rgit.pdb -Report crash.txt
#
# Both are of the release the report names. The symbols are in `rgit-x64-symbols.zip`.
param(
    [Parameter(Mandatory)] [string] $Program,
    [Parameter(Mandatory)] [string] $Symbols,
    [Parameter(Mandatory)] [string] $Report
)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class Symbols {
    [DllImport("dbghelp.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool SymInitializeW(IntPtr process, string path, bool all);
    [DllImport("dbghelp.dll")]
    static extern uint SymSetOptions(uint options);
    [DllImport("dbghelp.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern ulong SymLoadModuleExW(IntPtr process, IntPtr file, string image, string name,
        ulong start, uint size, IntPtr data, uint flags);
    [DllImport("dbghelp.dll", SetLastError = true)]
    static extern bool SymFromAddrW(IntPtr process, ulong address, out ulong away, IntPtr symbol);

    [DllImport("dbghelp.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool SymGetLineFromAddrW64(IntPtr process, ulong address, out uint away,
        ref Line line);

    [StructLayout(LayoutKind.Sequential)]
    struct Line {
        public uint Size;
        public IntPtr Key;
        public uint Number;
        public IntPtr File;
        public ulong Address;
    }

    static readonly IntPtr Us = new IntPtr(0x5247);
    static ulong start;

    public static void Load(string program, string folder) {
        SymSetOptions(0x12);
        if (!SymInitializeW(Us, folder, false)) throw new Exception("dbghelp does not start");
        start = SymLoadModuleExW(Us, IntPtr.Zero, program, null, 0x10000000, 0, IntPtr.Zero, 0);
        if (start == 0) throw new Exception("the program cannot be read");
    }

    public static string Name(ulong address) {
        // It is where the call returns to. The call itself stands before that.
        address = start + address - 1;
        // SYMBOL_INFOW: 84 bytes and the name.
        IntPtr symbol = Marshal.AllocHGlobal(88 + 2 * 1000);
        try {
            for (int i = 0; i < 88; i += 4) Marshal.WriteInt32(symbol, i, 0);
            Marshal.WriteInt32(symbol, 0, 88);
            Marshal.WriteInt32(symbol, 80, 1000);
            ulong away;
            if (!SymFromAddrW(Us, address, out away, symbol)) return "?";
            string name = Marshal.PtrToStringUni(IntPtr.Add(symbol, 84));
            Line line = new Line();
            line.Size = (uint)Marshal.SizeOf(typeof(Line));
            uint column;
            if (!SymGetLineFromAddrW64(Us, address, out column, ref line)) return name;
            return name + "  " + Marshal.PtrToStringUni(line.File) + ":" + line.Number;
        } finally { Marshal.FreeHGlobal(symbol); }
    }
}
'@

# The program names its symbols as they were called when it was built.
$folder = Join-Path ([IO.Path]::GetTempPath()) "rgit-where-$PID"
New-Item -ItemType Directory $folder | Out-Null
try {
    Copy-Item $Program "$folder\rgit.exe"
    Copy-Item $Symbols "$folder\rgit.pdb"
    [Symbols]::Load("$folder\rgit.exe", $folder)
    foreach ($line in Get-Content -Encoding UTF8 $Report) {
        if ($line -match '^0x([0-9a-f]+)$') {
            "$line  $([Symbols]::Name([Convert]::ToUInt64($Matches[1], 16)))"
        } else { $line }
    }
} finally { Remove-Item -Recurse -Force $folder -ErrorAction SilentlyContinue }
