using System;
using System.IO;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
namespace CodexMatrix;
internal static class HistoryChecks
{
    static IEnumerable<T> Views<T>(DependencyObject source) where T : DependencyObject {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(source); i++) {
            var child = VisualTreeHelper.GetChild(source, i);
            if (child is T match) yield return match;
            foreach(var descendant in Views<T>(child)) yield return descendant;
        }
    }
    internal static void Run(Action<string> log) {
        using var vm = new MatrixVm(new WorkspaceStore(Path.Combine(Environment.CurrentDirectory, Guid.NewGuid().ToString())));
        var w = new MainWindow { DataContext = vm, ShowActivated = false, ShowInTaskbar = false, WindowStartupLocation = WindowStartupLocation.Manual, Left = -8500, Top = -8500, Width = 1100, Height = 710 };
        void Flush() { w.UpdateLayout(); w.Dispatcher.Invoke(() => {},DispatcherPriority.ApplicationIdle); }
        w.Show(); void Snapshot(string name) {
            Flush(); GC.Collect(); GC.WaitForPendingFinalizers(); GC.Collect(); Flush();
            using var p = System.Diagnostics.Process.GetCurrentProcess();
            log($"{name} MB private={p.PrivateMemorySize64/1048576} managed={GC.GetTotalMemory(false)/1048576} WS={p.WorkingSet64/1048576} peak={p.PeakWorkingSet64/1048576} rich={Views<MarkdownView>(w).Count()}");
        }
        for(int i = 0; i < 6; i++){
            var card = new ChatCard(new SavedChat("fake-"+i, "Conversación de prueba "+i,AppContext.BaseDirectory, "",[],[],null,null));
            card.Status = "En espera"; card.HasMore = true;
            vm.Cards.Add(card);
        }
        Snapshot("empty");
        foreach(var count in new[]{4,12,24}) {
            foreach(var card in vm.Cards) {
                while(card.Messages.Count < count*2) {
                    int index = card.Messages.Count;
                    card.Messages.Add(new ChatMessage("user-"+index,"user","¿Qué falta revisar en móvil?"));
                    card.Messages.Add(new ChatMessage("a-"+index,"assistant","## Pruebas "+index+"\n**Control** con `código` y [enlace](https://example.com).\n\n|Prueba|Estado|\n|---|---|\n|Basal|OK|\n```csharp\nvar a = 1;\n```\nAcá termina la respuesta."));
                }
            }
            Snapshot(count+" turns");
        }
        if (Views<MarkdownView>(w).Count() >= 144) throw new Exception("Offscreen controls retained");
        var h = Views<ScrollViewer>(w).First(v=>v.Name=="History");
        void Check(string msg, bool ok) {log($"{msg} {ok} {h.VerticalOffset}/{h.ScrollableHeight}"); if(!ok) throw new Exception(msg);}
        Check("at end",h.VerticalOffset==h.ScrollableHeight);
        var height=h.ExtentHeight;
        h.ScrollToTop(); Flush(); Check("top",h.VerticalOffset==0 && h.ExtentHeight==height);
        h.ScrollToVerticalOffset(345); Flush(); Check("middle",Math.Abs(h.VerticalOffset-345)<1 && h.ExtentHeight==height);
        h.ScrollToEnd(); Flush(); Check("bottom",h.VerticalOffset==h.ScrollableHeight && h.ExtentHeight==height);
        w.FocusCard(vm.Cards[0]); Flush(); Check("expanded",h.VerticalOffset==h.ScrollableHeight);
        w.FocusCard(null); Flush(); Check("restored",h.VerticalOffset==h.ScrollableHeight);
        h.ScrollToTop(); Flush();
        var c = vm.Cards[0];
        var before=h.ExtentHeight;
        h.Tag=before;
        c.MergeHistory(Enumerable.Range(0, 16).Select(n => new ChatMessage("new"+n,n%2==0?"assistant":"user","Anterior "+n)).Concat(c.Messages).ToArray());
        Flush(); Check("prepend", Math.Abs(h.VerticalOffset - (h.ExtentHeight-before)) < 1);
        for (int n=0;n<4;n++) {
            for(double y=0;y<=h.ScrollableHeight;y+=150){h.ScrollToVerticalOffset(y);Flush();}
            h.ScrollToEnd(); Flush();
            Snapshot("cycle "+n);
        }
        h.ScrollToVerticalOffset(300); Flush();
        c.Messages.Add(new ChatMessage("last","assistant","Respuesta final")); Flush();
        Check("append while reading",Math.Abs(h.VerticalOffset - 300)<1);
        h.ScrollToEnd(); Flush();
        Check("display last",Views<MarkdownView>(h).Any(x=>x.SourceText=="Respuesta final"));
        Snapshot("final");
        w.Close();
    }
}
