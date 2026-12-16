using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;

namespace CodexMatrix;

internal static class Program
{
    [STAThread]
    public static int Main(string[] args)
    {
        var clock = Stopwatch.StartNew();
        var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
        app.Startup += async (_, _) =>
        {
            try { await Run(args.Single(), clock); app.Shutdown(0); }
            catch (Exception ex) { Console.Error.WriteLine(ex); app.Shutdown(1); }
        };
        return app.Run();
    }

    static IEnumerable<ScrollViewer> Histories(DependencyObject parent)
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(parent); i++)
        {
            var child = VisualTreeHelper.GetChild(parent, i);
            if (child is ScrollViewer { Name: "History" } history) yield return history;
            else foreach (var item in Histories(child)) yield return item;
        }
    }

    static async Task Run(string path, Stopwatch clock)
    {
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        var lab = Path.GetFullPath("../../../../../../.tmp/", AppContext.BaseDirectory);
        if (!Path.IsPathFullyQualified(path) || !Path.GetFullPath(path).StartsWith(lab, StringComparison.OrdinalIgnoreCase)
            || !path.EndsWith(".csv", StringComparison.OrdinalIgnoreCase))
            throw new ArgumentException("Expected a new CSV file inside the benchmark directory.");
        var folder = Path.Combine(Path.GetDirectoryName(path)!, Guid.NewGuid().ToString("N"));
        Diagnostics.DirectoryPath = Path.Combine(folder, "Diagnostics");
        using var csv = new StreamWriter(new FileStream(path, FileMode.CreateNew, FileAccess.Write)) { AutoFlush = true };
        csv.WriteLine("stage,ws_mib,private_mib,cpu_ms,elapsed_ms");
        using var p = Process.GetCurrentProcess();
        using var vm = new MatrixVm(new WorkspaceStore(folder));
        var w = new MainWindow { DataContext = vm, ShowActivated = false, ShowInTaskbar = false,
            WindowStartupLocation = WindowStartupLocation.Manual, Left = -8500, Top = -8500, Width = 1100, Height = 710 };
        async Task Sample(string stage, int delay = 1000)
        {
            await Task.Delay(delay);
            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
            p.Refresh();
            csv.WriteLine(FormattableString.Invariant($"{stage},{p.WorkingSet64/1048576d:F3},{p.PrivateMemorySize64/1048576d:F3},{p.TotalProcessorTime.TotalMilliseconds:F3},{clock.Elapsed.TotalMilliseconds:F3}"));
        }
        w.Show();
        for (int i = 0; i < 6; i++)
        {
            var card = new ChatCard(new SavedChat("fake-"+i, "Historial de ejemplo "+i, "C:/example", "", [], [], null, null));
            card.Status = "En espera";
            card.HasMore = true;
            vm.Cards.Add(card);
        }
        w.UpdateLayout();
        await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
        foreach (var count in new[] {4, 12, 24})
        {
            foreach (var card in vm.Cards)
            {
                while (card.Messages.Count < count*2)
                {
                    int index = card.Messages.Count;
                    card.Messages.Add(new ChatMessage("user-"+index,"user","¿Qué falta revisar en móvil?"));
                    card.Messages.Add(new ChatMessage("a-"+index,"assistant","## Pruebas "+index+"\n**Control** con `código` y [enlace](https://example.com).\n\n|Prueba|Estado|\n|---|---|\n|Basal|OK|\n```csharp\nvar a = 1;\n```\nAcá termina la respuesta."));
                }
            }
            await Sample(count.ToString());
        }
        await Sample("idle", 3000);
        if (Environment.GetEnvironmentVariable("MATRIX_LAB_PAUSE") == "1")
        {
            for (var i=1; i<=3; i++) await Sample($"pause{i}", 10000);
            w.Close();
            return;
        }
        var histories = Histories(w).ToArray();
        var h = histories.Single(x => x.DataContext == vm.Cards[0]);
        if (histories.Length != 6 || h.ScrollableHeight < 3000 || h.VerticalOffset != h.ScrollableHeight)
            throw new InvalidOperationException($"Unexpected layout {histories.Length}, {h.VerticalOffset}/{h.ScrollableHeight}");
        for (int cycle = 0; cycle < 4; cycle++)
        {
            foreach (int step in new[] {-150, 150})
            {
                for (int i = 0; i < 20; i++)
                {
                    h.ScrollToVerticalOffset(h.VerticalOffset + step);
                    await Task.Delay(25);
                }
            }
        }
        await Sample("scroll");
        w.Close();
    }
}
