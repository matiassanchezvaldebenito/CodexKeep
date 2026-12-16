using System.Windows;
using System.Runtime.CompilerServices;

[assembly: InternalsVisibleTo("MatrixVerification")]
namespace CodexMatrix;

public partial class App : Application
{
    private MatrixVm? vm;
    private WindowsShell? shell;
    private bool shuttingDown;

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        DispatcherUnhandledException += HandleUiFailure;
        AppDomain.CurrentDomain.UnhandledException += HandleFatalError;
        TaskScheduler.UnobservedTaskException += HandleBackgroundError;
        try
        {
            if (!WindowsShell.TryAcquire()) { Shutdown(); return; }
            vm = new MatrixVm(new WorkspaceStore());
            MainWindow = new MainWindow { DataContext = vm };
            shell = new WindowsShell(MainWindow, () => vm.HasWork);
            vm.Attention += shell.Show;
            vm.ReplyReady += shell.ReplyReady;
            MainWindow.Show();
            vm.Start();
        }
        catch (Exception ex)
        {
            Diagnostics.Record("startup", ex);
            MessageBox.Show(ex.Message, "Codex Matrix", MessageBoxButton.OK, MessageBoxImage.Error);
            Shutdown(1);
        }
    }

    private void HandleUiFailure(object sender, System.Windows.Threading.DispatcherUnhandledExceptionEventArgs e)
    {
        e.Handled = true;
        Diagnostics.Record("ui-failure", e.Exception);
        if (shuttingDown) return;
        shuttingDown = true;
        FlushWorkspace();
        MessageBox.Show("Matrix encontró un error y se cerrará. Al volver a abrirla, comprueba el último envío en el historial.",
            "Codex Matrix", MessageBoxButton.OK, MessageBoxImage.Error);
        Shutdown(1);
    }

    private void FlushWorkspace()
    {
        try { vm?.Flush(); }
        catch (Exception ex) { Diagnostics.Record("workspace-flush", ex); }
    }

    protected override void OnSessionEnding(SessionEndingCancelEventArgs e)
    {
        FlushWorkspace();
        base.OnSessionEnding(e);
    }

    private static void HandleFatalError(object sender, UnhandledExceptionEventArgs e)
    {
        if (e.ExceptionObject is Exception error) Diagnostics.Record("fatal-error", error);
    }

    private static void HandleBackgroundError(object? sender, UnobservedTaskExceptionEventArgs e)
    {
        Diagnostics.Record("background-task", e.Exception.GetBaseException());
        e.SetObserved();
    }

    protected override void OnExit(ExitEventArgs e)
    {
        shuttingDown = true;
        if (vm != null && shell != null)
        {
            vm.Attention -= shell.Show;
            vm.ReplyReady -= shell.ReplyReady;
        }
        // Keep the single-instance lock until the workspace has finished saving.
        try { vm?.Dispose(); }
        catch (Exception ex) { Diagnostics.Record("workspace-exit", ex); }
        try { shell?.Dispose(); }
        catch (Exception ex) { Diagnostics.Record("shell-exit", ex); }
        TaskScheduler.UnobservedTaskException -= HandleBackgroundError;
        AppDomain.CurrentDomain.UnhandledException -= HandleFatalError;
        DispatcherUnhandledException -= HandleUiFailure;
        base.OnExit(e);
    }
}
