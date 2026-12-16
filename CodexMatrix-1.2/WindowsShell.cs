using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Threading;
using Microsoft.Win32;
using Forms = System.Windows.Forms;

namespace CodexMatrix;

internal sealed class WindowsShell : IDisposable
{
    private const string PreferencesKey = @"Software\CodexMatrix\Desktop";
    private const string StartupKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
    private const string StartupName = "CodexMatrix";
    private const int HotkeyMessage = 0x0312;
    private const int HotkeyId = 0x4D58;
    private const int NoRepeat = 0x4000;
    private static readonly (string Name, int Modifiers, char Key)[] Shortcuts =
    {
        ("Desactivado", 0, '\0'),
        ("Ctrl + Alt + M", 3, 'M'),
        ("Ctrl + Alt + X", 3, 'X'),
        ("Ctrl + Mayús + M", 6, 'M')
    };

    private static EventWaitHandle? activation;
    private readonly Window window;
    private readonly Func<bool> hasWork;
    private readonly Forms.NotifyIcon tray;
    private readonly Forms.ContextMenuStrip menu = new();
    private readonly Forms.ToolStripMenuItem autorun = new("Iniciar con Windows");
    private readonly Forms.ToolStripMenuItem shortcut = new("Atajo para mostrar u ocultar");
    private readonly Forms.ToolStripMenuItem exit = new("Salir");
    private readonly DispatcherTimer watch = new() { Interval = TimeSpan.FromSeconds(2) };
    private readonly RegisteredWaitHandle activationListener;
    private HwndSource? source;
    private WindowState previousState = WindowState.Normal;
    private int selectedShortcut;
    private bool exitWhenIdle;
    private bool disposed;

    [DllImport("user32.dll")]
    private static extern bool RegisterHotKey(IntPtr hwnd, int id, int modifiers, int key);
    [DllImport("user32.dll")]
    private static extern bool UnregisterHotKey(IntPtr hwnd, int id);

    public static bool TryAcquire()
    {
        string name = @"Local\CodexMatrix.Activate." + WindowsIdentity.GetCurrent().User!.Value;
        var signal = new EventWaitHandle(false, EventResetMode.AutoReset, name, out bool created);
        if (!created)
        {
            signal.Set();
            signal.Dispose();
            return false;
        }
        activation = signal;
        return true;
    }

    public WindowsShell(Window window, Func<bool> hasWork)
    {
        this.window = window;
        this.hasWork = hasWork;
        var icon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!)
            ?? (System.Drawing.Icon)System.Drawing.SystemIcons.Application.Clone();
        tray = new Forms.NotifyIcon { Icon = icon, Text = "Codex Matrix", ContextMenuStrip = menu };
        menu.Items.Add("Mostrar Matrix", null, (_, _) => Show());
        menu.Items.Add(autorun);
        menu.Items.Add(shortcut);
        for (int i = 0; i < Shortcuts.Length; i++)
        {
            int index = i;
            shortcut.DropDownItems.Add(Shortcuts[index].Name, null, (_, _) => SetShortcut(index, true));
        }
        menu.Items.Add("Abrir diagnóstico local · " + Diagnostics.Version, null, (_, _) => OpenDiagnostics());
        menu.Items.Add(new Forms.ToolStripSeparator());
        menu.Items.Add(exit);
        menu.Opening += (_, _) =>
        {
            using var run = Registry.CurrentUser.OpenSubKey(StartupKey);
            autorun.Checked = run?.GetValue(StartupName) as string == StartupCommand;
            exit.Text = hasWork() ? "Salir al terminar las tareas" : "Salir";
        };
        autorun.Click += (_, _) => ChangeStartup();
        exit.Click += (_, _) => window.Close();
        tray.DoubleClick += (_, _) => Show();
        tray.BalloonTipClicked += (_, _) => Show();
        tray.Visible = true;
        window.Closing += Closing;
        watch.Tick += (_, _) =>
        {
            if (exitWhenIdle && !hasWork()) window.Close();
        };
        var handle = new WindowInteropHelper(window).EnsureHandle();
        source = HwndSource.FromHwnd(handle);
        source?.AddHook(Messages);
        using var preferences = Registry.CurrentUser.OpenSubKey(PreferencesKey);
        int indexSaved = preferences?.GetValue("Shortcut") as int? ?? 0;
        SetShortcut(indexSaved >= 0 && indexSaved < Shortcuts.Length ? indexSaved : 0, false);
        activationListener = ThreadPool.RegisterWaitForSingleObject(activation!,
            (_, _) => window.Dispatcher.BeginInvoke(Show), null, Timeout.Infinite, false);
    }

    private static string StartupCommand => $"\"{Environment.ProcessPath}\"";

    private void ChangeStartup()
    {
        try
        {
            using var run = Registry.CurrentUser.CreateSubKey(StartupKey);
            if (autorun.Checked) run.DeleteValue(StartupName, false);
            else run.SetValue(StartupName, StartupCommand);
        }
        catch (Exception ex) when (ex is UnauthorizedAccessException or IOException or System.Security.SecurityException)
        {
            Diagnostics.Record("startup-preference", ex);
            Notify("Windows no permitió cambiar el inicio automático.");
        }
    }

    private void SetShortcut(int index, bool persist)
    {
        if (source is null) return;
        if (selectedShortcut != 0) UnregisterHotKey(source.Handle, HotkeyId);
        var choice = Shortcuts[index];
        if (index != 0 && !RegisterHotKey(source.Handle, HotkeyId, choice.Modifiers | NoRepeat, choice.Key))
        {
            var old = Shortcuts[selectedShortcut];
            index = selectedShortcut != 0 && RegisterHotKey(source.Handle, HotkeyId, old.Modifiers | NoRepeat, old.Key)
                ? selectedShortcut : 0;
            persist = false;
            Notify("Ese atajo está ocupado. Elige otro desde el icono de Matrix.");
        }
        selectedShortcut = index;
        for (int i = 0; i < shortcut.DropDownItems.Count; i++)
            ((Forms.ToolStripMenuItem)shortcut.DropDownItems[i]).Checked = i == index;
        if (!persist) return;
        try
        {
            using var preferences = Registry.CurrentUser.CreateSubKey(PreferencesKey);
            preferences.SetValue("Shortcut", index);
        }
        catch (Exception ex) when (ex is UnauthorizedAccessException or IOException or System.Security.SecurityException)
        {
            Diagnostics.Record("shortcut-preference", ex);
            Notify("El atajo funcionará solo durante esta sesión.");
        }
    }

    private IntPtr Messages(IntPtr hwnd, int message, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (message == HotkeyMessage && wParam.ToInt32() == HotkeyId)
        {
            handled = true;
            if (window.IsActive && window.IsVisible) Hide();
            else Show();
        }
        return IntPtr.Zero;
    }

    private void Closing(object? sender, CancelEventArgs args)
    {
        if (args.Cancel || !hasWork()) return;
        args.Cancel = true;
        Hide();
        exitWhenIdle = true;
        watch.Start();
        Notify("Matrix seguirá en la bandeja hasta terminar las tareas. Haz doble clic para volver.");
    }

    private void Hide()
    {
        if (window.WindowState != WindowState.Minimized) previousState = window.WindowState;
        window.Hide();
    }

    public void Show()
    {
        if (disposed) return;
        exitWhenIdle = false;
        watch.Stop();
        window.Show();
        if (window.WindowState == WindowState.Minimized) window.WindowState = previousState;
        window.Activate();
    }

    private void OpenDiagnostics()
    {
        try
        {
            if (window.DataContext is MatrixVm vm) vm.CaptureMemory();
            Directory.CreateDirectory(Diagnostics.DirectoryPath);
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(Diagnostics.DirectoryPath)
            {
                UseShellExecute = true
            })?.Dispose();
        }
        catch (Exception ex) when (ex is Win32Exception or IOException or UnauthorizedAccessException)
        {
            Diagnostics.Record("open-diagnostics", ex);
            Notify("Windows no pudo abrir la carpeta de diagnóstico.");
        }
    }

    public void ReplyReady(ChatCard card)
    {
        if (disposed || window.Dispatcher.HasShutdownStarted) return;
        if (!window.Dispatcher.CheckAccess())
        {
            window.Dispatcher.InvokeAsync(() => ReplyReady(card));
            return;
        }
        if (Application.Current.Windows.OfType<Window>().Any(open => open.IsActive)) return;
        Notify("Hay una respuesta nueva. Abre Matrix para verla.");
    }

    private void Notify(string text)
    {
        if (disposed) return;
        try { tray.ShowBalloonTip(5000, "Codex Matrix", text, Forms.ToolTipIcon.Info); }
        catch (Exception ex) when (ex is Win32Exception or InvalidOperationException)
        {
            Diagnostics.Record("tray-notification", ex);
        }
    }

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        window.Closing -= Closing;
        watch.Stop();
        activationListener.Unregister(null);
        activation?.Dispose();
        activation = null;
        if (source is { IsDisposed: false })
        {
            if (selectedShortcut != 0) UnregisterHotKey(source.Handle, HotkeyId);
            source.RemoveHook(Messages);
        }
        tray.Visible = false;
        tray.Icon?.Dispose();
        tray.Dispose();
        menu.Dispose();
    }
}
