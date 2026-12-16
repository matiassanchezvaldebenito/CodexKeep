using System.Text;

namespace CodexMatrix;

internal static class Diagnostics
{
    private const long MaxBytes = 64 * 1024;
    private static readonly object Gate = new();

    internal static string DirectoryPath { get; set; } = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "CodexMatrix", "Diagnostics");
    internal static readonly string Version = typeof(Diagnostics).Assembly.GetName().Version?.ToString(3) ?? "desconocida";

    // Keep the local log independent of chat text, exception messages, stack traces and paths.
    internal static void Record(string stage, Exception ex) => Record(stage, ex, 0);
    internal static void Record(string stage, Exception ex, int slot, int attempt = 0)
    {
        try
        {
            if (stage.Length is 0 or > 40 || stage.Any(c => !char.IsAsciiLetter(c) && c != '-' && c != '.'))
                stage = "other";
            var cause = ex.GetBaseException();
            string entry = $"{stage}\t{ex.GetType().Name}\t0x{ex.HResult:X8}\t{Version}\tcard={slot}\tattempt={attempt}\tcause={cause.GetType().Name}\t0x{cause.HResult:X8}{Environment.NewLine}";
            Append(entry);
        }
        catch (Exception) { }
    }

    internal static void Recovered(int slot, int failures) =>
        Append($"history.recovered\tcard={slot}\tfailures={failures}{Environment.NewLine}");

    internal static void Snapshot(int? child, int cards, int messages)
    {
        try
        {
            var ui = MemorySample.Read(Environment.ProcessId);
            var server = child.HasValue ? MemorySample.Read(child.Value) : "idle";
            Append($"memory\tcards={cards}\tmessages={messages}\tui={ui}\tserver={server}{Environment.NewLine}");
        }
        catch (Exception) { }
    }

    private static void Append(string entry)
    {
        try
        {
            entry = $"{DateTimeOffset.Now:O}\t{entry}";
            lock (Gate)
            {
                Directory.CreateDirectory(DirectoryPath);
                string path = Path.Combine(DirectoryPath, "matrix.log");
                if (File.Exists(path) && new FileInfo(path).Length + Encoding.UTF8.GetByteCount(entry) > MaxBytes)
                    File.Move(path, path + ".previous", true);
                File.AppendAllText(path, entry);
            }
        }
        catch (Exception)
        {
            // A diagnostic write must never interrupt an operation or mask the original failure.
        }
    }
}
