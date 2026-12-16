using System.Diagnostics;
using System.Runtime.InteropServices;

namespace CodexMatrix;

internal static class MemorySample
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Counters
    {
        public uint Size, PageFaults;
        public nuint PeakWorkingSet, WorkingSet, PeakPaged, Paged, PeakNonPaged, NonPaged,
            Pagefile, PeakPagefile, PrivateCommit, PrivateWorkingSet;
        public ulong SharedCommit;
    }

    [DllImport("kernel32.dll")]
    private static extern bool K32GetProcessMemoryInfo(IntPtr process, ref Counters counters, uint size);

    internal static string Read(int pid)
    {
        try
        {
            using var p = Process.GetProcessById(pid);
            var data = new Counters { Size = (uint)Marshal.SizeOf<Counters>() };
            var resident = K32GetProcessMemoryInfo(p.Handle, ref data, data.Size) && data.PrivateWorkingSet > 0
                ? (data.PrivateWorkingSet / 1048576).ToString() : "n/a";
            return $"wsMiB:{p.WorkingSet64/1048576},privateWsMiB:{resident},commitMiB:{p.PrivateMemorySize64/1048576}";
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or
            System.ComponentModel.Win32Exception or EntryPointNotFoundException) { return "unavailable"; }
    }
}
