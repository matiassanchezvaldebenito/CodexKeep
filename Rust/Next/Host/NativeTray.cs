using System.Runtime.InteropServices;
using System.Windows.Interop;
using System.Windows.Threading;
using Forms = System.Windows.Forms;

namespace CodexMatrix;

internal sealed class NativeTray : IDisposable
{
    [DllImport("user32")] static extern bool ShowWindow(nint hwnd, int command);
    [DllImport("user32")] static extern bool IsIconic(nint hwnd);
    [DllImport("user32")] static extern bool SetForegroundWindow(nint hwnd);
    [DllImport("user32")] static extern nint GetForegroundWindow();
    [DllImport("user32")] static extern bool RegisterHotKey(nint hwnd, int id, int mods, int key);
    [DllImport("user32")] static extern bool UnregisterHotKey(nint hwnd, int id);

    private const int Hotkey = 0x4D52;
    private readonly nint hwnd;
    private readonly Forms.ContextMenuStrip menu = new();
    private readonly Forms.NotifyIcon tray;
    private readonly RegisteredWaitHandle listener;
    private readonly Dispatcher dispatcher = Dispatcher.CurrentDispatcher;
    private readonly (string label, int mods, char key)[] shortcuts =
        [("Desactivado", 0, '\0'), ("Ctrl + Alt + M", 3, 'M'), ("Ctrl + Alt + X", 3, 'X'), ("Ctrl + Mayús + M", 6, 'M')];
    private int selected;
    private bool disposed;
    public bool ExitWhenIdle { get; private set; }

    public NativeTray(nint hwnd, EventWaitHandle signal, Action close, Action diagnostics)
    {
        this.hwnd = hwnd;
        menu.Items.Add("Mostrar CodexKeep", null, (_, _) => Show());
        // Per-user opt-in for this build only. Never change the installed Matrix entry.
        var login=new Forms.ToolStripMenuItem("Iniciar CodexKeep con Windows");
        const string key=@"Software\Microsoft\Windows\CurrentVersion\Run";
        const string name="CodexMatrixRustLab";
        string command="\"" + Environment.ProcessPath + "\"";
        try {
            using var existing=Microsoft.Win32.Registry.CurrentUser.OpenSubKey(key);
            login.Checked=existing?.GetValue(name) as string==command;
        } catch(Exception ex){Diagnostics.Record("startup.read",ex);login.Enabled=false;}
        login.Click+=(_,_)=>{
            try {
                using var run=Microsoft.Win32.Registry.CurrentUser.CreateSubKey(key);
                if(login.Checked) run.DeleteValue(name,false);else run.SetValue(name,command);
                login.Checked=run.GetValue(name) as string==command;
            }catch(Exception ex){Diagnostics.Record("startup.write",ex);Notify("No se pudo cambiar el inicio automático.");}
        };
        menu.Items.Add(login);
        var shortcut = new Forms.ToolStripMenuItem("Atajo para mostrar u ocultar");
        menu.Items.Add(shortcut);
        for (int i = 0; i < shortcuts.Length; i++)
        {
            int choice = i;
            shortcut.DropDownItems.Add(shortcuts[i].label, null, (_, _) => Select(choice));
        }
        menu.Items.Add("Abrir diagnóstico local", null, (_, _) => diagnostics());
        menu.Items.Add("Salir", null, (_, _) => close());
        tray = new Forms.NotifyIcon
        {
            Text = "CodexKeep", ContextMenuStrip = menu,
            Icon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!),
            Visible = true
        };
        tray.DoubleClick += (_, _) => Show();
        tray.BalloonTipClicked += (_, _) => Show();
        listener = ThreadPool.RegisterWaitForSingleObject(signal, (_, _) => dispatcher.InvokeAsync(Show), null, Timeout.Infinite, false);
        ComponentDispatcher.ThreadPreprocessMessage += HotkeyMessage;
        int saved = 0;
        try { if (File.Exists(Preference)) int.TryParse(File.ReadAllText(Preference), out saved); }
        catch (Exception ex) { Diagnostics.Record("shortcut.read", ex); }
        Select(saved >= 0 && saved < shortcuts.Length ? saved : 0, false);

        void Select(int index, bool save = true)
        {
            if (selected == index && save) return;
            if (selected != 0) UnregisterHotKey(hwnd, Hotkey);
            bool Register(int i) => i == 0 || RegisterHotKey(hwnd, Hotkey, shortcuts[i].mods | 0x4000, shortcuts[i].key);
            if (!Register(index))
            {
                Notify("Ese atajo ya está ocupado.");
                index = Register(selected) ? selected : 0;
                save = false;
            }
            selected = index;
            for (int i = 0; i < shortcuts.Length; i++)
                ((Forms.ToolStripMenuItem)shortcut.DropDownItems[i]).Checked = i == index;
            if (!save) return;
            try
            {
                Directory.CreateDirectory(Path.GetDirectoryName(Preference)!);
                File.WriteAllText(Preference, index.ToString());
            }
            catch (Exception ex) { Diagnostics.Record("shortcut", ex); Notify("No se pudo guardar el atajo."); }
        }
    }

    private static string Preference => Path.Combine(Path.GetDirectoryName(Diagnostics.DirectoryPath)!, "shortcut.txt");

    private void HotkeyMessage(ref MSG message, ref bool handled)
    {
        if (message.hwnd != hwnd || message.message != 0x0312 || message.wParam != Hotkey) return;
        handled = true;
        if (GetForegroundWindow() == hwnd) ShowWindow(hwnd, 0);
        else Show();
    }

    public void Show()
    {
        if (disposed) return;
        ExitWhenIdle = false;
        ShowWindow(hwnd, IsIconic(hwnd) ? 9 : 5);
        SetForegroundWindow(hwnd);
    }

    public void Reply(ChatCard card)
    {
        if (GetForegroundWindow() != hwnd) Notify("Hay una respuesta nueva. Abre CodexKeep para verla.");
    }

    public void WaitForTasks()
    {
        ExitWhenIdle = true;
        ShowWindow(hwnd, 0);
        Notify("CodexKeep seguirá en la bandeja hasta terminar las tareas. Haz doble clic para volver.");
    }

    private void Notify(string text)
    {
        try { tray.ShowBalloonTip(5000, "CodexKeep", text, Forms.ToolTipIcon.Info); }
        catch (Exception ex) { Diagnostics.Record("tray", ex); }
    }

    public void Dispose()
    {
        disposed = true;
        listener.Unregister(null);
        ComponentDispatcher.ThreadPreprocessMessage -= HotkeyMessage;
        if (selected != 0) UnregisterHotKey(hwnd, Hotkey);
        tray.Visible = false;
        tray.Icon?.Dispose();
        tray.Dispose();
        menu.Dispose();
    }
}
