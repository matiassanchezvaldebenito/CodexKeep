using System.Diagnostics;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media.Imaging;
using Microsoft.Win32;

namespace CodexMatrix;

internal static class Dialogs
{
    public static async Task Run(string action, int i, string value, MatrixVm vm, IntPtr hwnd)
    {
        // Capture before any dialog pumps messages, including common file dialogs.
        var card = vm.Cards.ElementAtOrDefault(i);
        switch (action)
        {
            case "add":
                if (vm.Cards.Count < 6) await Add(vm, hwnd);
                return;
            case "diag":
                vm.CaptureMemory();
                Directory.CreateDirectory(Diagnostics.DirectoryPath);
                Process.Start(new ProcessStartInfo(Diagnostics.DirectoryPath) { UseShellExecute = true });
                return;
            case "link":
                if (Uri.TryCreate(value, UriKind.Absolute, out var url) &&
                    url.Scheme is "http" or "https" && url.Host.Length > 0 && url.UserInfo.Length == 0 &&
                    System.Windows.Forms.MessageBox.Show(new Owner(hwnd), url.AbsoluteUri, "¿Abrir en el navegador?",
                        System.Windows.Forms.MessageBoxButtons.YesNo, System.Windows.Forms.MessageBoxIcon.Question,
                        System.Windows.Forms.MessageBoxDefaultButton.Button2) == System.Windows.Forms.DialogResult.Yes)
                    Process.Start(new ProcessStartInfo(url.AbsoluteUri) { UseShellExecute = true });
                return;
        }
        if (card == null) return;
        switch (action)
        {
            case "rename":
            case "note":
                Edit(vm, card, hwnd, action == "note");
                break;
            case "repo":
                Repositories(vm, card, hwnd);
                break;
            case "attach":
                using (var picker = new System.Windows.Forms.OpenFileDialog { Title = "Adjuntar archivos", Multiselect = true })
                    if (picker.ShowDialog(new Owner(hwnd)) == System.Windows.Forms.DialogResult.OK && vm.Cards.Contains(card))
                        Attach(card, picker.FileNames);
                break;
            case "drop":
                Attach(card, value.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries));
                break;
            case "removeFile":
                if (int.TryParse(value, out int index) && index >= 0 && index < card.Files.Count)
                    card.Files.RemoveAt(index);
                break;
            case "paste":
                if (Clipboard.ContainsFileDropList())
                {
                    if (vm.Cards.Contains(card)) Attach(card, Clipboard.GetFileDropList().Cast<string>());
                    break;
                }
                if (Clipboard.GetImage() is not { } image || !vm.Cards.Contains(card)) break;
                var folder = Path.Combine(Path.GetDirectoryName(Diagnostics.DirectoryPath)!, "Data", "Paste");
                Directory.CreateDirectory(folder);
                var file = Path.Combine(folder, $"captura-{Guid.NewGuid():N}.png");
                var encoder = new PngBitmapEncoder();
                encoder.Frames.Add(BitmapFrame.Create(image));
                using (var stream = File.Create(file)) encoder.Save(stream);
                card.Files.Add(file);
                break;
        }
    }

    private sealed class Owner(IntPtr hwnd) : System.Windows.Forms.IWin32Window
    {
        public IntPtr Handle => hwnd;
    }

    private static void Attach(ChatCard card, IEnumerable<string> paths)
    {
        foreach (var path in paths)
            if (File.Exists(path) && !card.Files.Contains(path, StringComparer.OrdinalIgnoreCase))
                card.Files.Add(path);
    }

    private static Window Dialog(IntPtr hwnd, string title, double height, out DockPanel body, out StackPanel actions)
    {
        body = new DockPanel { Margin = new Thickness(16) };
        actions = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right };
        DockPanel.SetDock(actions, Dock.Bottom);
        body.Children.Add(actions);
        var window = new Window {
            Title = title, Width = 620, Height = height, MinWidth = 520, MinHeight = height,
            Content = body, ShowInTaskbar = false, WindowStartupLocation = WindowStartupLocation.CenterOwner,
            FontSize = 14, Background = System.Windows.Media.Brushes.White
        };
        new WindowInteropHelper(window).Owner = hwnd;
        return window;
    }

    private static Button Option(Panel panel, string label, Action action)
    {
        var button = new Button { Content = label, Padding = new Thickness(12, 5, 12, 5), Margin = new Thickness(6, 10, 0, 0) };
        button.Click += (_, _) => action();
        panel.Children.Add(button);
        return button;
    }

    private static void Edit(MatrixVm vm, ChatCard card, IntPtr hwnd, bool note)
    {
        var window = Dialog(hwnd, note ? "Nota privada · " + card.Title : "Editar título en CodexKeep",
            note ? 320 : 160, out var body, out var actions);
        var edit = new TextBox {
            Text = note ? card.Note : card.Title, AcceptsReturn = note, Padding = new Thickness(6),
            TextWrapping = note ? TextWrapping.Wrap : TextWrapping.NoWrap,
            VerticalScrollBarVisibility = note ? ScrollBarVisibility.Auto : ScrollBarVisibility.Disabled
        };
        body.Children.Add(edit);
        Option(actions, "Cancelar", window.Close).IsCancel = true;
        var save = Option(actions, "Guardar", () => window.DialogResult = true);
        save.IsDefault = !note;
        edit.TextChanged += (_, _) => save.IsEnabled = note || !string.IsNullOrWhiteSpace(edit.Text);
        window.Loaded += (_, _) => { edit.Focus(); if (!note) edit.SelectAll(); };
        if (window.ShowDialog() != true || !vm.Cards.Contains(card)) return;
        if (note) card.Note = edit.Text;
        else if (!string.IsNullOrWhiteSpace(edit.Text)) card.Title = edit.Text.Trim();
    }

    private static void Repositories(MatrixVm vm, ChatCard card, IntPtr hwnd)
    {
        var window = Dialog(hwnd, "Repositorios · " + card.Title, 330, out var body, out var actions);
        var list = new ListBox { SelectionMode = SelectionMode.Extended };
        var paths = new System.Collections.ObjectModel.ObservableCollection<string>(card.Repositories);
        list.ItemsSource = paths;
        var hint = new TextBlock { Text = "Deja la lista vacía para volver a la detección automática.", Margin = new Thickness(0, 0, 0, 10) };
        DockPanel.SetDock(hint, Dock.Top);
        body.Children.Add(hint);
        body.Children.Add(list);
        Option(actions, "Añadir carpetas…", () => {
            var picker = new OpenFolderDialog { Title = "Seleccionar repositorios o worktrees", Multiselect = true };
            if (Directory.Exists(card.Cwd)) picker.InitialDirectory = card.Cwd;
            if (picker.ShowDialog(window) == true)
                foreach (var path in picker.FolderNames)
                    if (!paths.Contains(path, StringComparer.OrdinalIgnoreCase)) paths.Add(path);
        });
        var remove = Option(actions, "Quitar", () => {
            foreach (var path in list.SelectedItems.Cast<string>().ToArray()) paths.Remove(path);
        });
        remove.IsEnabled = false;
        list.SelectionChanged += (_, _) => remove.IsEnabled = list.SelectedIndex >= 0;
        Option(actions, "Cancelar", window.Close).IsCancel = true;
        Option(actions, "Guardar", () => window.DialogResult = true).IsDefault = true;
        if (window.ShowDialog() == true && vm.Cards.Contains(card)) vm.SetRepositories(card, paths.ToArray());
    }

    private static async Task Add(MatrixVm vm, IntPtr hwnd)
    {
        var window = Dialog(hwnd, "Añadir conversación", 470, out var body, out var actions);
        var search = new TextBox { Padding = new Thickness(6), ToolTip = "Buscar por título o carpeta" };
        var state = new TextBlock { Margin = new Thickness(0, 8, 0, 8), TextWrapping = TextWrapping.Wrap };
        var list = new ListBox();
        foreach (var control in new FrameworkElement[] { search, state, list })
        {
            DockPanel.SetDock(control, Dock.Top);
            body.Children.Add(control);
        }
        ChatInfo? selected = null;
        string? folder = null;
        int version = 0;
        void Choose()
        {
            if (list.SelectedItem is not ListBoxItem { Tag: ChatInfo info }) return;
            selected = info;
            window.DialogResult = true;
        }
        Option(actions, "Filtrar carpeta…", () => {
            var picker = new OpenFolderDialog { Title = "Buscar conversaciones de esta carpeta" };
            if (picker.ShowDialog(window) == true) search.Text = picker.FolderName;
        });
        Option(actions, "Nuevo chat…", () => {
            var picker = new OpenFolderDialog { Title = "Carpeta para la conversación" };
            if (Path.IsPathFullyQualified(search.Text) && Directory.Exists(search.Text)) picker.InitialDirectory = search.Text;
            if (picker.ShowDialog(window) != true) return;
            folder = picker.FolderName;
            window.DialogResult = true;
        });
        Option(actions, "Cancelar", window.Close).IsCancel = true;
        var add = Option(actions, "Añadir", Choose);
        add.IsDefault = true;
        add.IsEnabled = false;
        list.SelectionChanged += (_, _) => add.IsEnabled = list.SelectedIndex >= 0;
        list.MouseDoubleClick += (_, e) => {
            if (e.OriginalSource is DependencyObject source && ItemsControl.ContainerFromElement(list, source) is ListBoxItem)
                Choose();
        };
        search.PreviewKeyDown += (_, e) => {
            if (e.Key is not (Key.Down or Key.Up) || list.Items.Count == 0) return;
            list.SelectedIndex = Math.Clamp(list.SelectedIndex + (e.Key == Key.Down ? 1 : -1), 0, list.Items.Count - 1);
            list.ScrollIntoView(list.SelectedItem);
            e.Handled = true;
        };

        async Task Refresh()
        {
            int request = ++version;
            list.Items.Clear();
            state.Text = "Buscando chats…";
            try
            {
                await Task.Delay(180);
                if (request != version) return;
                var matches = await vm.SearchAsync(search.Text.Trim());
                if (request != version) return;
                foreach (var info in matches.Where(info => !vm.Cards.Any(card => card.Id == info.Id)))
                    list.Items.Add(new ListBoxItem {
                        Tag = info, Content = info.Title + Environment.NewLine + info.Cwd,
                        Padding = new Thickness(6), ToolTip = info.Cwd
                    });
                state.Text = list.Items.Count == 0 ? "No hay otros chats que coincidan." : "Buscar por título o carpeta";
                if (list.Items.Count > 0) list.SelectedIndex = 0;
            }
            catch (Exception error)
            {
                if (request == version) state.Text = error.Message;
            }
        }
        window.Closed += (_, _) => version++;
        window.Loaded += (_, _) => { search.Focus(); _ = Refresh(); };
        search.TextChanged += (_, _) => _ = Refresh();
        if (window.ShowDialog() != true || vm.Cards.Count >= 6) return;
        if (selected != null) await vm.AddAsync(selected);
        else if (folder != null) await vm.CreateAsync(folder);
    }
}
