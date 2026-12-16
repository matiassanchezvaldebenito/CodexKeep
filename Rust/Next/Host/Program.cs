global using System;
global using System.Collections.Generic;
global using System.IO;
global using System.Linq;
global using System.Threading;
global using System.Threading.Tasks;
using System.Collections.Specialized;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows;
using System.Windows.Threading;

namespace CodexMatrix;

internal sealed partial class Program
{
    [UnmanagedFunctionPointer(CallingConvention.Cdecl, CharSet = CharSet.Unicode)]
    private delegate void Callback(string action, int index, string? value);

    [DllImport("matrix_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern nint create_matrix(Callback callback, int bench);
    [DllImport("matrix_native", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern void update_matrix(string data);
    [DllImport("matrix_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern void destroy_matrix();
    [DllImport("matrix_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern void scroll_matrix(int delta);

    private readonly Application app = new() { ShutdownMode = ShutdownMode.OnExplicitShutdown };
    private readonly DispatcherTimer repaint = new() { Interval = TimeSpan.FromMilliseconds(40) };
    private readonly Stack<(ChatCard card, int index)> removed = new();
    // A new card acquires its Codex thread ID during the first send.
    // Its editor, focus, zoom and history must stay attached to the same pane.
    private readonly System.Runtime.CompilerServices.ConditionalWeakTable<ChatCard, string> paneKeys = new();
    private ChatCard[] shown = [];
    private readonly HashSet<ChatCard> reviewing = new();
    private string[][] shownFiles = [];
    private MatrixVm vm = null!;
    private NativeTray? tray;
    private nint hwnd;
    private bool offline, closed;
    private string? warning;

    [STAThread]
    public static int Main(string[] args)
    {
        var clock = Stopwatch.StartNew();
        SynchronizationContext.SetSynchronizationContext(new DispatcherSynchronizationContext());
        return new Program().Run(args, clock);
    }

    private int Run(string[] args, Stopwatch clock)
    {
        string? csv = args is ["--bench" or "--verify", var path] ? path : null;
        offline = csv != null || args is ["--offline"];
        if (!offline && args.Length != 0) return 2;
        string root = offline
            ? Path.Combine(Path.GetTempPath(), "CodexMatrixRust", Guid.NewGuid().ToString("N"))
            : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "CodexMatrixRust");
        Diagnostics.DirectoryPath = Path.Combine(root, "Diagnostics");
        using var single = new EventWaitHandle(false, EventResetMode.AutoReset,
            offline ? null : @"Local\CodexMatrixRust.Activate." + System.Security.Principal.WindowsIdentity.GetCurrent().User!.Value,
            out bool first);
        if (!first) { single.Set(); return 0; }
        Callback callback = Receive;
        try
        {
            vm = new MatrixVm(new WorkspaceStore(Path.Combine(root, "Data")));
            vm.PropertyChanged += Changed;
            vm.Cards.CollectionChanged += CardsChanged;
            foreach (var card in vm.Cards) Watch(card, true);
            repaint.Tick += (_, _) => Publish();
            app.SessionEnding += (_, _) => FlushWorkspace();
            app.DispatcherUnhandledException += (_, e) =>
            {
                e.Handled = true;
                Diagnostics.Record("ui-failure", e.Exception);
                if (closed) return;
                closed = true;
                repaint.Stop();
                FlushWorkspace();
                if (csv == null)
                    MessageBox.Show("CodexKeep se cerrará por un error. Al volver, comprueba el último envío en el historial.",
                        "CodexKeep", MessageBoxButton.OK, MessageBoxImage.Error);
                app.Shutdown(1);
            };
            AppDomain.CurrentDomain.UnhandledException += (_, e) =>
            {
                if (e.ExceptionObject is Exception error) Diagnostics.Record("fatal-error", error);
            };
            TaskScheduler.UnobservedTaskException += (_, e) => Diagnostics.Record("task-error", e.Exception);
            app.Startup += async (_, _) =>
            {
                try
                {
                    hwnd = create_matrix(callback, csv == null ? 0 : 1);
                    if (hwnd == 0) throw new InvalidOperationException("No se pudo crear la ventana de CodexKeep.");
                    if (offline) Seed(csv == null || args[0]=="--verify" ? 4 : 0);
                    Publish();
                    if (csv != null)
                    {
                        if(args[0]=="--verify") await VerifyNative(csv); else await Benchmark(csv, clock);
                        destroy_matrix();
                    }
                    else if (!offline)
                    {
                        tray = new NativeTray(hwnd, single, Close, () => Receive("diag", -1, ""));
                        vm.Attention += tray.Show;
                        vm.ReplyReady += tray.Reply;
                        vm.Start();
                    }
                }
                catch (Exception ex) { Fail(ex); }
            };
            return app.Run();
        }
        catch (Exception ex) { Fail(ex); return 1; }
        finally
        {
            repaint.Stop();
            tray?.Dispose();
            vm?.Dispose();
            GC.KeepAlive(callback);
        }

        void FlushWorkspace()
        {
            try { vm.Flush(); }
            catch (Exception ex) { Diagnostics.Record("workspace-flush", ex); }
        }

        void Fail(Exception ex)
        {
            Diagnostics.Record("host", ex);
            if (csv == null) MessageBox.Show(ex.Message, "CodexKeep", MessageBoxButton.OK, MessageBoxImage.Error);
            app.Shutdown(1);
        }
    }

    private void Watch(ChatCard card, bool attach)
    {
        if (attach)
        {
            card.PropertyChanged += Changed;
            card.Messages.CollectionChanged += Changed;
            card.Files.CollectionChanged += Changed;
        }
        else
        {
            card.PropertyChanged -= Changed;
            card.Messages.CollectionChanged -= Changed;
            card.Files.CollectionChanged -= Changed;
        }
    }

    private void CardsChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        if (e.OldItems != null) foreach (ChatCard card in e.OldItems) Watch(card, false);
        if (e.NewItems != null) foreach (ChatCard card in e.NewItems) Watch(card, true);
        Changed(sender, e);
    }

    // 1.2 refreshes history only after draining the local queue. Keep confirmed
    // replies visible until the authoritative collection replaces them.
    private sealed class TurnPreview
    {
        public string Text = "";
        public readonly Queue<(string Prompt, string Answer)> Completed = new();
    }
    private readonly System.Runtime.CompilerServices.ConditionalWeakTable<ChatCard, TurnPreview> previews = new();

    private static string Outgoing(string text, string[] files)
    {
        if (files.Length == 0) return text;
        return text + (text.Length == 0 ? "" : "\n") + "Adjuntos: " +
            string.Join(", ", files.Select(Path.GetFileName));
    }

    private void Changed(object? sender, EventArgs e)
    {
        if (sender is ChatCard { Busy: true } c && e is System.ComponentModel.PropertyChangedEventArgs property)
        {
            if (property.PropertyName == nameof(ChatCard.PendingText) && c.PendingText is string text)
                previews.GetOrCreateValue(c).Text = text;
            if (property.PropertyName == nameof(ChatCard.PendingId) && c.PendingId == null &&
                c.LastResult is { } result && previews.TryGetValue(c, out var preview))
            {
                preview.Completed.Enqueue((Outgoing(preview.Text, c.PendingFiles), result.Answer));
                while (preview.Completed.Count > c.Turns) preview.Completed.Dequeue();
                preview.Text = "";
            }
        }
        else if (sender is System.Collections.ObjectModel.ObservableCollection<ChatMessage> history)
        {
            foreach (var owner in vm.Cards)
                if (owner.Messages == history) previews.Remove(owner);
        }
        if (!closed && !repaint.IsEnabled) repaint.Start();
    }

    private void Publish()
    {
        repaint.Stop();
        if (closed) return;
        if (tray?.ExitWhenIdle == true && !vm.HasWork) { Close(); return; }
        var data = new StringBuilder();
        void Line(params object?[] fields)
        {
            for (int i = 0; i < fields.Length; i++)
            {
                if (i != 0) data.Append('\t');
                if (fields[i] is bool b) data.Append(b ? '1' : '0');
                else data.Append(fields[i]?.ToString()?.Replace("\\", "\\\\").Replace("\n", "\\n")
                    .Replace("\r", "\\r").Replace("\t", "\\t").Replace('\0', '�'));
            }
            data.Append('\n');
        }
        Line(warning ?? (offline ? "Modo sin conexión · Datos de prueba" : vm.Notice), offline ? removed.Count > 0 : vm.CanUndo);
        shown = vm.Cards.ToArray();
        shownFiles = shown.Select(c => c.Files.ToArray()).ToArray();
        foreach (var c in shown)
        {
            Line("C", paneKeys.GetValue(c, static _ => Guid.NewGuid().ToString("N")), c.Title, c.GitLabel, c.Status, c.Draft, c.Note, c.Busy, c.Running,
                c.Unread, c.Conflict, c.HasMore, c.HasNext, c.Uncertain, c.DesktopOnly, c.ModelLabel,
                string.Join("|", c.Files.Select(Path.GetFileName)), c.Cwd);
            foreach (var m in c.Messages) Line(m.Role == "user" ? "U" : "A", m.Text);
            if (previews.TryGetValue(c, out var preview))
                foreach (var turn in preview.Completed)
                {
                    Line("U", turn.Prompt);
                    if (turn.Answer.Length > 0) Line("A", turn.Answer);
                }
            if (c.Busy && c.PendingId != null)
            {
                var outgoing = Outgoing(c.PendingText ?? "", c.PendingFiles);
                if (outgoing.Length > 0) Line("U", outgoing);
            }
            if (c.Streaming.Length != 0) Line("A", c.Streaming);
        }
        update_matrix(data.ToString());
    }

    private void Close()
    {
        if (closed) return;
        if (vm.HasWork) { tray?.WaitForTasks(); return; }
        destroy_matrix();
    }

    private async void Receive(string action, int index, string? raw)
    {
        try
        {
            if (closed) return;
            var value = raw ?? "";
            switch (action)
            {
                case "closing": Close(); return;
                case "closed":
                    closed = true;
                    _ = app.Dispatcher.BeginInvoke(() => app.Shutdown());
                    return;
                case "copy": Clipboard.SetText(value); return;
                case "undo":
                    if (!offline) vm.Undo();
                    else if (vm.Cards.Count < 6 && removed.TryPop(out var entry)) vm.Cards.Insert(Math.Min(entry.index, vm.Cards.Count), entry.card);
                    Publish();
                    return;
            }
            // Until the next frame an index still refers to the previously displayed card.
            var card = shown.ElementAtOrDefault(index);
            if (action is not ("add" or "diag" or "link") &&
                (card == null || vm.Cards.ElementAtOrDefault(index) != card)) return;
            if (warning != null && action is not ("read" or "draft")) { warning = null; Changed(null, EventArgs.Empty); }
            // A delayed callback must never act on files different from those displayed.
            if (action is "send" or "queue" or "removeFile" && !shownFiles[index].SequenceEqual(card!.Files))
            {
                warning = "Los adjuntos cambiaron. Revísalos antes de continuar.";
                Publish();
                return;
            }
            if (action == "draft") { card!.Draft = value; return; }
            if (offline && action is "add" or "send" or "queue" or "stop" or "resolve" or "open" or "link")
            {
                warning = "Acción no disponible sin conexión.";
                Changed(null, EventArgs.Empty);
                return;
            }
            if (action is "add" or "rename" or "note" or "repo" or "attach" or "paste" or "removeFile" or "drop" or "diag" or "link")
            {
                await Dialogs.Run(action, index, value, vm, hwnd);
                if (action is "attach" or "paste" or "removeFile" or "drop") Publish();
                return;
            }
            if (card == null) return;
            switch (action)
            {
                case "send":
                case "queue":
                    if (card.Uncertain || card.HasNext || (string.IsNullOrWhiteSpace(value) && card.Files.Count == 0)) return;
                    // Never reinterpret a stale second Enter as an instruction to queue.
                    if (card.Busy != (action == "queue")) return;
                    if (card.Draft.ReplaceLineEndings() != value.ReplaceLineEndings())
                    {
                        Publish();
                        return;
                    }
                    if (card.Busy)
                    {
                        vm.QueueNext(card);
                        Publish();
                    }
                    else
                    {
                        var sending = vm.SendAsync(card);
                        Publish();
                        await sending;
                    }
                    break;
                case "cancelNext": vm.CancelNext(card); Publish(); break;
                case "more":
                    if (offline) { Fill(card, card.Messages.Count / 2 + 4); card.HasMore = false; }
                    else await vm.MoreAsync(card);
                    break;
                case "stop":
                    if (card.Busy) await vm.StopAsync(card);
                    else if (card.Running) vm.OpenCodex(card);
                    break;
                case "resolve":
                    if (!card.Uncertain || !reviewing.Add(card)) return;
                    try { await vm.ResolvePendingAsync(card); }
                    finally { reviewing.Remove(card); Publish(); }
                    break;
                case "read": vm.MarkRead(card); break;
                case "discard":
                    if (offline) { removed.Push((card, index)); vm.Cards.Remove(card); }
                    else vm.Discard(card);
                    Publish();
                    break;
                case "move" when int.TryParse(value, out int target): vm.Move(card, target); Publish(); break;
                case "open": vm.OpenCodex(card); break;
                case "desktop" when !card.Busy && !card.Uncertain: card.DesktopOnly = !card.DesktopOnly; break;
            }
        }
        catch (Exception ex)
        {
            Diagnostics.Record("host.action", ex);
            if (!closed) { warning = ex.Message; Changed(null, EventArgs.Empty); }
        }
    }

    private void Seed(int turns)
    {
        for (int i = 0; i < 6; i++)
        {
            var card = new ChatCard(new SavedChat("fake-" + i, "Conversación de prueba " + i, AppContext.BaseDirectory, "", [], [], null, null))
                { Status = "En espera", HasMore = true };
            Fill(card, turns);
            vm.Cards.Add(card);
        }
    }

    private static void Fill(ChatCard card, int count)
    {
        while (card.Messages.Count < count * 2)
        {
            int index = card.Messages.Count;
            card.Messages.Add(new ChatMessage("user-" + index, "user", "¿Qué falta revisar en móvil?"));
            card.Messages.Add(new ChatMessage("a-" + index, "assistant", "## Pruebas " + index + "\n**Control** con `código` y [enlace](https://example.com).\n\n|Prueba|Estado|\n|---|---|\n|Basal|OK|\n```csharp\nvar a = 1;\n```\nAcá termina la respuesta."));
        }
    }

    private async Task Benchmark(string path, Stopwatch clock)
    {
        if (!path.EndsWith(".csv", StringComparison.OrdinalIgnoreCase)) throw new ArgumentException("Usa un archivo CSV.");
        using var csv = new StreamWriter(path) { AutoFlush = true };
        csv.WriteLine("stage,ws_mib,private_mib,cpu_ms,elapsed_ms");
        using var p = Process.GetCurrentProcess();
        async Task Sample(string stage, int delay = 1000)
        {
            await Task.Delay(delay);
            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
            p.Refresh();
            csv.WriteLine(FormattableString.Invariant($"{stage},{p.WorkingSet64/1048576d:F3},{p.PrivateMemorySize64/1048576d:F3},{p.TotalProcessorTime.TotalMilliseconds:F3},{clock.Elapsed.TotalMilliseconds:F3}"));
        }
        foreach (int count in new[] { 4, 12, 24 })
        {
            foreach (var card in vm.Cards) Fill(card, count);
            Publish();
            await Sample(count.ToString());
        }
        await Sample("idle", 3000);
        if (Environment.GetEnvironmentVariable("MATRIX_LAB_PAUSE") == "1")
        {
            for (int i = 1; i <= 3; i++) await Sample($"pause{i}", 10000);
            return;
        }
        if(vm.Cards.Count!=6 || inspect_matrix(0,5)<3000 || inspect_matrix(0,4)!=inspect_matrix(0,5)) throw new InvalidOperationException("Layout"); for (int cycle = 0; cycle < 4; cycle++)
            foreach (int step in new[] { -150, 150 })
                for (int i = 0; i < 20; i++)
                {
                    scroll_matrix(step);
                    await Task.Delay(25);
                }
        if(inspect_matrix(0,4)!=inspect_matrix(0,5)) throw new InvalidOperationException("Scroll"); await Sample("scroll");
    }
}
