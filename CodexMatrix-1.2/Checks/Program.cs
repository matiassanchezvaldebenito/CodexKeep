using CodexMatrix;
using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Runtime.InteropServices;

internal static class Program
{
    [DllImport("kernel32.dll")]
    static extern bool QueryUnbiasedInterruptTime(out long ticks);
    static TimeSpan Awake() => QueryUnbiasedInterruptTime(out long ticks)
        ? TimeSpan.FromTicks(ticks) : throw new InvalidOperationException("No se pudo medir la actividad de Windows.");
    static void Log(string message) => File.AppendAllText("result.log", DateTimeOffset.Now.ToString("O")+" "+message+Environment.NewLine);
    static void Verify(bool ok, string step)
    {
        if (!ok) throw new InvalidOperationException(step);
        Log("PASS "+step);
    }

    [STAThread]
    public static void Main(string[] args)
    {
        var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
        app.Startup += async (_, _) =>
        {
            try { await Run(args); Log("FIN"); app.Shutdown(0); }
            catch (Exception ex) { Log("FAIL "+ex.GetType().Name+" "+ex.StackTrace); app.Shutdown(1); }
        };
        app.Run();
    }

    static async Task Run(string[] args)
    {
        var folder = Path.Combine(Environment.CurrentDirectory, Guid.NewGuid().ToString("N"));
        Diagnostics.DirectoryPath = Path.Combine(folder, "Diagnostics");
        if (args is ["--history"]) { HistoryChecks.Run(Log); return; }
        var store = new WorkspaceStore(folder);
        var hours = args.Length == 2 ? double.Parse(args[1], System.Globalization.CultureInfo.InvariantCulture) : 0;
        using var vm = new MatrixVm(store);
        await vm.CreateAsync(folder);
        var draft = vm.Cards.Single();
        draft.Note = "Privado";
        draft.Draft = "pendiente";
        draft.Busy = true;
        vm.QueueNext(draft);
        draft.Draft = "posterior";
        vm.Flush();
        var saved = new WorkspaceStore(folder);
        using (var restarted = new MatrixVm(saved))
        {
            var recovered = restarted.Cards.Single();
            Verify(!recovered.HasNext && recovered.Draft.Contains("pendiente") &&
                recovered.Draft.Contains("posterior") && recovered.Note=="Privado", "restore-queue-without-send");
        }
        vm.CancelNext(draft);
        draft.Busy = false;
        vm.Discard(draft);
        using (var reopened = new MatrixVm(saved))
        {
            reopened.Undo();
            Verify(reopened.Cards.Single().Note=="Privado", "undo-after-restart");
        }
        if (args.Length == 0)
        {
            await ConnectionChecks.RunAsync();
            Verify(true, "connection-checks");
            await Offline(vm);
            return;
        }
        var ids=JsonSerializer.Deserialize<string[]>(File.ReadAllText(args[0]))!;
        Verify(ids.Length==6 && ids.Distinct().Count()==6 && ids.All(x=>Guid.TryParse(x,out _)), "fixture");
        var window=new MainWindow {DataContext=vm,Width=1170,Height=800,ShowActivated=false,ShowInTaskbar=false};
        Application.Current.MainWindow=window;
        window.WindowStartupLocation=WindowStartupLocation.Manual;
        window.Left=SystemParameters.VirtualScreenLeft-2000;
        window.Top=SystemParameters.VirtualScreenTop;
        window.Show();
        window.Measure(new Size(1170,800));
        window.Arrange(new Rect(0,0,1170,800));
        foreach (string id in ids) await vm.AddAsync(new ChatInfo(id, "Prueba · "+(vm.Cards.Count+1), folder));
        window.Measure(new Size(1170,800));
        window.Arrange(new Rect(0,0,1170,800));
        window.UpdateLayout();
        await Task.Delay(500);
        Verify(vm.Cards.All(c=>c.Messages.Any() && !c.Busy && !c.Uncertain), "histories");
        Verify(vm.Cards.All(c=>window.SendButton(c)!=null),"six-cards");
        vm.Start();
        var bitmap=new RenderTargetBitmap(1170,800,96,96,PixelFormats.Pbgra32);
        bitmap.Render(window);
        var encoder=new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using (var image=File.Create("matrix.png")) encoder.Save(image);
        window.Hide();
        using var process=Process.GetCurrentProcess();
        var start=Awake();
        var cpu=process.TotalProcessorTime;
        var last=TimeSpan.Zero;
        int count=0;
        do
        {
            await Task.Delay(count++==0 ? 30000 : 60000);
            process.Refresh();
            var current=process.TotalProcessorTime;
            var elapsed=Awake()-start;
            double usage=(current-cpu).TotalMilliseconds / Math.Max(1,(elapsed-last).TotalMilliseconds)*100/Environment.ProcessorCount;
            var aux=vm.ServerPid is int pid ? MemorySample.Read(pid) : "idle";
            Log($"sample n={count} awake={elapsed} cpu={usage:F3} ui={MemorySample.Read(process.Id)} server={aux} errors={vm.Cards.Count(c=>c.HasError)}");
            cpu=current;
            last=elapsed;
            Verify(vm.Cards.Count==6 && vm.Cards.All(c=>c.Messages.Count>0 && !c.Busy && !c.HasError && !c.Uncertain),"stable");
        } while(last.TotalHours<hours && !File.Exists("stop"));
        Log($"duration={last} samples={count}");
    }

    static async Task Offline(MatrixVm vm)
    {
        vm.Undo();
        var card=vm.Cards.Single();
        int calls=0;
        var stamp=await vm.ReadOnlyAsync(()=>++calls==1 ? Task.FromException<int>(new IOException("PRIVATE_TEXT")) : Task.FromResult(12),
            ()=>true,card,default);
        Verify(calls==2 && stamp==12,"retry-read");
        calls=0;
        try
        {
            await vm.ReadOnlyAsync<int>(()=>{calls++;throw new IOException();},()=>false,card,default);
            throw new InvalidOperationException();
        }
        catch(IOException){ Verify(calls==1,"stale-request-not-replayed"); }
        int resets=0;
        card.Messages.CollectionChanged+=(_,e)=>{ if(e.Action==System.Collections.Specialized.NotifyCollectionChangedAction.Reset)resets++; };
        ChatMessage Msg(int i)=>new(i.ToString(),"assistant","Mensaje "+i);
        var all=Enumerable.Range(0,22).Select(Msg).ToArray();
        foreach(var next in new[]{ all[3..7],all[3..8],all[0..8],all[3..11],all[4..10],all,all[12..],Array.Empty<ChatMessage>() })
        {
            card.MergeHistory(next);
            Verify(card.Messages.SequenceEqual(next) && !card.MergeHistory(next),"history-preserved");
        }
        Verify(resets==0,"no-resets");
        vm.CaptureMemory();
        string log=File.ReadAllText(Path.Combine(Diagnostics.DirectoryPath,"matrix.log"));
        Verify(!log.Contains("PRIVATE_TEXT") && log.Contains("card=1") && log.Contains("history.recovered") &&
            log.Contains("privateWsMiB:") && log.Contains("server=idle"),"private-diagnostics");
        Log(MemorySample.Read(Environment.ProcessId));
        Verify(Awake()>TimeSpan.Zero,"awake-clock");
    }
}
