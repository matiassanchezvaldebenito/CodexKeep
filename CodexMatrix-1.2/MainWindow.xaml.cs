using System.Collections.Specialized;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Microsoft.Win32;

namespace CodexMatrix;

public partial class MainWindow : Window
{
    private MatrixVm Vm => (MatrixVm)DataContext;
    private ChatCard? expanded;
    private ChatCard? dragSource;
    private Point dragStart;
    private int searchVersion;
    private bool adding;
    private readonly HashSet<string> projects = new(StringComparer.OrdinalIgnoreCase);

    public MainWindow()
    {
        InitializeComponent();
        DataContextChanged += (_, e) =>
        {
            if (e.OldValue is MatrixVm old) old.Cards.CollectionChanged -= CardsChanged;
            if (e.NewValue is MatrixVm next)
            {
                next.Cards.CollectionChanged += CardsChanged;
                ArrangeCards();
            }
        };
        Chats.ItemContainerGenerator.StatusChanged += (_, _) =>
        {
            if (Chats.ItemContainerGenerator.Status == GeneratorStatus.ContainersGenerated) ArrangeCards();
        };
    }

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr handle, int attribute, ref int value, int size);

    private void ApplyDarkTitle(object sender, EventArgs e)
    {
        int enabled = 1;
        DwmSetWindowAttribute(new WindowInteropHelper(this).Handle, 20, ref enabled, sizeof(int));
    }

    private static ChatCard Chat(object sender) => (ChatCard)((FrameworkElement)sender).DataContext;
    private static T? ParentOf<T>(DependencyObject? child) where T : DependencyObject
    {
        while (child != null)
        {
            if (child is T match) return match;
            child = child is Visual ? VisualTreeHelper.GetParent(child) : LogicalTreeHelper.GetParent(child);
        }
        return null;
    }

    private T? Part<T>(ChatCard card, string name) where T : FrameworkElement
    {
        if (Chats.ItemContainerGenerator.ContainerFromItem(card) is not ContentPresenter container) return null;
        container.ApplyTemplate();
        return container.ContentTemplate?.FindName(name, container) as T;
    }

    internal Button? SendButton(ChatCard card) => Part<Button>(card, "Send");

    private void CardsChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        if (expanded != null && !Vm.Cards.Contains(expanded)) expanded = null;
        ArrangeCards();
    }

    private void ViewportChanged(object sender, SizeChangedEventArgs e) => ArrangeCards();

    private void ArrangeCards()
    {
        if (DataContext is not MatrixVm vm || Chats == null) return;
        foreach (ChatCard card in vm.Cards)
        {
            if (Chats.ItemContainerGenerator.ContainerFromItem(card) is FrameworkElement container)
                container.Visibility = expanded == null || card == expanded ? Visibility.Visible : Visibility.Collapsed;
        }

        Back.Visibility = expanded == null ? Visibility.Collapsed : Visibility.Visible;
        Empty.Visibility = vm.Cards.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        AddChat.IsEnabled = vm.Cards.Count < 6;
        AddChat.ToolTip = AddChat.IsEnabled ? "Continuar o crear una conversación" : "Hay seis chats. Descarta uno para añadir otro.";
        int count = expanded == null ? vm.Cards.Count : 1;
        double width = Viewport.ActualWidth - 14;
        int columns = MatrixPanel.Columns(count, width - 12);
        int rows = (count + columns - 1) / columns;
        Chats.Height = Math.Max(rows * 268, Math.Max(1, Viewport.ActualHeight - 14));
    }

    internal void FocusCard(ChatCard? card)
    {
        expanded = card;
        ArrangeCards();
        Viewport.ScrollToTop();
        if (card != null) Part<TextBox>(card, "Composer")?.Focus();
    }

    private void ExpandClick(object sender, RoutedEventArgs e) => FocusCard(expanded == null ? Chat(sender) : null);
    private void Restore(object sender, RoutedEventArgs e) => FocusCard(null);
    private void DiscardClick(object sender, RoutedEventArgs e) => Vm.Discard(Chat(sender));
    private void UndoClick(object sender, RoutedEventArgs e) { FocusCard(null); Vm.Undo(); }
    private void ReadCard(object sender, RoutedEventArgs e)
    {
        if (((FrameworkElement)sender).DataContext is ChatCard { Unread: true } card) Vm.MarkRead(card);
    }

    private void RememberDrag(object sender, MouseButtonEventArgs e)
    {
        var source = e.OriginalSource as DependencyObject;
        dragSource = ParentOf<Button>(source) == null && ParentOf<TextBox>(source) == null ? Chat(sender) : null;
        dragStart = e.GetPosition(this);
    }

    private void StartDrag(object sender, MouseEventArgs e)
    {
        if (dragSource == null || e.LeftButton != MouseButtonState.Pressed || expanded != null) return;
        Vector distance = e.GetPosition(this) - dragStart;
        if (Math.Abs(distance.X) < SystemParameters.MinimumHorizontalDragDistance &&
            Math.Abs(distance.Y) < SystemParameters.MinimumVerticalDragDistance) return;
        var card = dragSource;
        dragSource = null;
        DragDrop.DoDragDrop((DependencyObject)sender, new DataObject(typeof(ChatCard), card), DragDropEffects.Move);
    }

    private void DragOverCard(object sender, DragEventArgs e)
    {
        if (!e.Data.GetDataPresent(typeof(ChatCard)) && !e.Data.GetDataPresent(DataFormats.FileDrop)) return;
        e.Effects = e.Data.GetDataPresent(typeof(ChatCard)) ? DragDropEffects.Move : DragDropEffects.Copy;
        e.Handled = true;
    }

    private void DropOnCard(object sender, DragEventArgs e)
    {
        ChatCard target = Chat(sender);
        if (e.Data.GetData(typeof(ChatCard)) is ChatCard card && Vm.Cards.Contains(card))
            Vm.Move(card, Vm.Cards.IndexOf(target));
        else if (e.Data.GetData(DataFormats.FileDrop) is string[] files)
            AttachFiles(target, files);
        else return;
        e.Handled = true;
    }

    private ContextMenu NewMenu(object sender) => new() {
        PlacementTarget = (Button)sender, Placement = PlacementMode.Bottom, Style = (Style)FindResource("MatrixMenu")
    };

    private void CardMenu(object sender, RoutedEventArgs e)
    {
        var card = Chat(sender);
        var menu = NewMenu(sender);
        void Option(string label, Action invoke)
        {
            var item = new MenuItem { Header = label };
            item.Click += (_, _) => invoke();
            menu.Items.Add(item);
        }
        if (!card.IsNew) Option("Abrir en Codex", () => Vm.OpenCodex(card));
        Option(string.IsNullOrEmpty(card.Note) ? "Añadir nota privada" : "Editar nota privada", () => ToggleNote(card));
        var desktop = new MenuItem {
            Header = "Usar Codex con terminal", IsCheckable = true,
            IsChecked = card.DesktopOnly, IsEnabled = !card.Busy && !card.Uncertain,
            ToolTip = "Desmarca para conversar directamente sin terminal."
        };
        desktop.Click += (_, _) => {
            card.DesktopOnly = desktop.IsChecked;
        };
        menu.Items.Add(desktop);
        Option("Editar título en Matrix", () => EditTitle(card));
        Option("Asociar repositorios…", () => PickRepos(card));
        if (card.Repositories.Length > 0)
            Option("Volver a detección automática", () => Vm.SetRepositories(card, []));
        if (!string.IsNullOrWhiteSpace(card.ModelLabel))
        {
            menu.Items.Add(new MenuItem { Header = card.ModelLabel, IsEnabled = false });
        }
        menu.IsOpen = true;
    }

    private void NoteClick(object sender, RoutedEventArgs e) => ToggleNote(Chat(sender));

    private void ToggleNote(ChatCard card)
    {
        if (Part<Border>(card, "NotePanel") is not { } panel) return;
        bool open = !panel.IsVisible;
        panel.Visibility = open ? Visibility.Visible : Visibility.Collapsed;
        Part<TextBox>(card, open ? "NoteEditor" : "Composer")?.Focus();
    }

    private void TitleDown(object sender, MouseButtonEventArgs e)
    {
        if (e.ClickCount == 2) EditTitle(Chat(sender));
    }

    private void EditTitle(ChatCard card)
    {
        if (Part<TextBox>(card, "NameEdit") is not { } edit) return;
        Part<TextBlock>(card, "TitleLabel")!.Visibility = Visibility.Collapsed;
        edit.Text = card.Title;
        edit.Visibility = Visibility.Visible;
        edit.Focus();
        edit.SelectAll();
    }

    private void RenameKey(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Enter && e.Key != Key.Escape) return;
        if (e.Key == Key.Escape) ((TextBox)sender).Text = Chat(sender).Title;
        e.Handled = true;
        Part<TextBox>(Chat(sender), "Composer")?.Focus();
    }

    private void RenameDone(object sender, KeyboardFocusChangedEventArgs e)
    {
        if (sender is not TextBox { DataContext: ChatCard card } edit) return;
        if (!string.IsNullOrWhiteSpace(edit.Text)) card.Title = edit.Text.Trim();
        edit.Visibility = Visibility.Collapsed;
        if (Part<TextBlock>(card, "TitleLabel") is { } label) label.Visibility = Visibility.Visible;
    }

    private void ReposClick(object sender, RoutedEventArgs e) => PickRepos(Chat(sender));
    private void PickRepos(ChatCard card)
    {
        var dialog = new OpenFolderDialog { Title = "Seleccionar repositorios o worktrees", Multiselect = true };
        if (Directory.Exists(card.Cwd)) dialog.InitialDirectory = card.Cwd;
        if (dialog.ShowDialog(this) == true) Vm.SetRepositories(card, dialog.FolderNames);
    }

    private void HistoryLoaded(object sender, RoutedEventArgs e) => ((ScrollViewer)sender).ScrollToEnd();

    private void HistoryChanged(object sender, ScrollChangedEventArgs e)
    {
        if (sender is not ScrollViewer history || e.OriginalSource != history) return;
        if (history.DataContext is ChatCard card && Part<Button>(card, "Latest") is { } latest)
            latest.Visibility = history.ScrollableHeight - history.VerticalOffset > 40 ? Visibility.Visible : Visibility.Collapsed;
        if (e.ExtentHeightChange == 0 && e.ViewportHeightChange == 0) return;
        if (history.Tag is double oldHeight)
        {
            history.ScrollToVerticalOffset(Math.Max(0, e.ExtentHeight - oldHeight));
            history.Tag = null;
            return;
        }
        double previousBottom = e.ExtentHeight - e.ExtentHeightChange - (e.ViewportHeight - e.ViewportHeightChange);
        if (previousBottom - (e.VerticalOffset - e.VerticalChange) < 12) history.ScrollToEnd();
    }

    private void LatestClick(object sender, RoutedEventArgs e) => Part<ScrollViewer>(Chat(sender), "History")?.ScrollToEnd();

    private void ForwardScroll(object sender, MouseWheelEventArgs e)
    {
        if (ParentOf<ScrollViewer>((DependencyObject)sender) is not { } history) return;
        var target = e.Delta > 0 && history.VerticalOffset <= 0 ||
                     e.Delta < 0 && history.VerticalOffset >= history.ScrollableHeight ? Viewport : history;
        target.ScrollToVerticalOffset(target.VerticalOffset - e.Delta * 0.5);
        e.Handled = true;
    }

    private async void EarlierClick(object sender, RoutedEventArgs e)
    {
        var button = (Button)sender;
        var history = ParentOf<ScrollViewer>(button);
        button.IsEnabled = false;
        if (history != null) history.Tag = history.ExtentHeight;
        try { await Vm.MoreAsync(Chat(sender)); }
        finally
        {
            button.IsEnabled = true;
            if (history != null) await Dispatcher.InvokeAsync(() => history.Tag = null, DispatcherPriority.ContextIdle);
        }
    }

    private async void SendClick(object sender, RoutedEventArgs e)
    {
        var card = Chat(sender);
        if (card.Uncertain || card.HasNext || (string.IsNullOrWhiteSpace(card.Draft) && card.Files.Count == 0)) return;
        if (card.Busy) { Vm.QueueNext(card); return; }
        Part<ScrollViewer>(card, "History")?.ScrollToEnd();
        await Vm.SendAsync(card);
    }

    private void CancelQueue(object sender, RoutedEventArgs e) => Vm.CancelNext(Chat(sender));

    private void OpenDesktop(object sender, RoutedEventArgs e) => Vm.OpenCodex(Chat(sender));
    private async void StopClick(object sender, RoutedEventArgs e) => await Vm.StopAsync(Chat(sender));
    private async void ResolveClick(object sender, RoutedEventArgs e) => await Vm.ResolvePendingAsync(Chat(sender));

    private void ComposerKey(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.V && Keyboard.Modifiers == ModifierKeys.Control)
        {
            // WPF's built-in paste command can be disabled for image-only clipboard data.
            try
            {
                if (Clipboard.GetDataObject() is { } data) e.Handled = PasteAttachment(Chat(sender), data);
            }
            catch (ExternalException ex)
            {
                e.Handled = true;
                MessageBox.Show(this, ex.Message, "Portapapeles ocupado", MessageBoxButton.OK, MessageBoxImage.Warning);
            }
            return;
        }
        if (e.Key != Key.Enter || Keyboard.Modifiers != ModifierKeys.None) return;
        e.Handled = true;
        if (!e.IsRepeat && SendButton(Chat(sender)) is { IsEnabled: true, IsVisible: true } send)
            send.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
    }

    private static void AttachFiles(ChatCard card, IEnumerable<string> paths)
    {
        foreach (var path in paths)
            if (File.Exists(path) && !card.Files.Contains(path, StringComparer.OrdinalIgnoreCase)) card.Files.Add(path);
    }

    private void AttachClick(object sender, RoutedEventArgs e)
    {
        var picker = new OpenFileDialog { Title = "Adjuntar archivos", Multiselect = true };
        if (picker.ShowDialog(this) == true) AttachFiles(Chat(sender), picker.FileNames);
    }

    private void FileLoaded(object sender, RoutedEventArgs e)
    {
        var button = (Button)sender;
        if (button.DataContext is string path)
            button.Content = new TextBlock { Text = Path.GetFileName(path) + "  ×", TextTrimming = TextTrimming.CharacterEllipsis };
    }

    private void RemoveFile(object sender, RoutedEventArgs e)
    {
        var button = (Button)sender;
        if (button.DataContext is string path && ParentOf<ItemsControl>(button)?.DataContext is ChatCard card)
            card.Files.Remove(path);
    }

    private void Paste(object sender, DataObjectPastingEventArgs e)
    {
        if (PasteAttachment(Chat(sender), e.SourceDataObject)) e.CancelCommand();
    }

    private bool PasteAttachment(ChatCard card, IDataObject data)
    {
        if (data.GetData(DataFormats.FileDrop) is string[] paths)
        {
            AttachFiles(card, paths);
            return true;
        }
        if (!data.GetDataPresent(DataFormats.Bitmap)) return false;
        try
        {
            if (Clipboard.GetImage() is not { } bitmap) return false;
            string folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "CodexMatrix", "Data", "Paste");
            Directory.CreateDirectory(folder);
            string file = Path.Combine(folder, $"captura-{Guid.NewGuid():N}.png");
            var encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(bitmap));
            using (var stream = File.Create(file)) encoder.Save(stream);
            card.Files.Add(file);
        }
        catch (Exception error) when (error is IOException or ExternalException or UnauthorizedAccessException or InvalidOperationException)
        {
            MessageBox.Show(this, error.Message, "No se pudo pegar la imagen", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
        return true;
    }

    private void WindowKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Escape) return;
        if (Overlay.IsVisible) ClosePicker();
        else if (Keyboard.FocusedElement is TextBox { Name: "NoteEditor", DataContext: ChatCard card }) ToggleNote(card);
        else if (expanded != null && (Keyboard.FocusedElement as TextBox)?.Name != "NameEdit") FocusCard(null);
        else return;
        e.Handled = true;
    }

    private void ShowPicker(object sender, RoutedEventArgs e)
    {
        projects.Clear();
        foreach (var card in Vm.Cards) projects.Add(card.Cwd);
        Chats.IsEnabled = false;
        Overlay.Visibility = Visibility.Visible;
        Search.Focus();
        if (Search.Text.Length == 0) RefreshSearch();
        else Search.Clear();
    }

    private void ClosePicker()
    {
        if (adding) return;
        searchVersion++;
        Overlay.Visibility = Visibility.Collapsed;
        Chats.IsEnabled = true;
        AddChat.Focus();
    }

    private void OverlayClick(object sender, MouseButtonEventArgs e)
    {
        if (e.OriginalSource == Overlay) ClosePicker();
    }

    private void HidePicker(object sender, RoutedEventArgs e) => ClosePicker();
    private void SearchChanged(object sender, TextChangedEventArgs e) => RefreshSearch();

    private void ChooseProject(object sender, RoutedEventArgs e)
    {
        var menu = NewMenu(sender);
        void AddFolder(string path)
        {
            var item = new MenuItem { Header = path.Length == 0 ? "Todos los proyectos" : path, IsCheckable = true,
                IsChecked = path.Equals(Search.Text, StringComparison.OrdinalIgnoreCase) };
            item.Click += (_, _) => { Search.Text = path; Search.SelectAll(); Search.Focus(); };
            menu.Items.Add(item);
        }
        AddFolder("");
        foreach (var path in projects.Where(Path.IsPathFullyQualified).Order(StringComparer.OrdinalIgnoreCase)) AddFolder(path);
        var browse = new MenuItem { Header = "Otra carpeta…" };
        browse.Click += (_, _) =>
        {
            var picker = new OpenFolderDialog { Title = "Buscar conversaciones de esta carpeta" };
            if (picker.ShowDialog(this) == true) Search.Text = picker.FolderName;
        };
        menu.Items.Add(browse);
        menu.IsOpen = true;
    }

    private async void RefreshSearch()
    {
        int version = ++searchVersion;
        Choices.ItemsSource = null;
        AddSelected.IsEnabled = false;
        PickerState.Text = "Buscando chats…";
        try
        {
            await Task.Delay(180);
            if (version != searchVersion) return;
            var matches = await Vm.SearchAsync(Search.Text.Trim());
            if (version != searchVersion) return;
            foreach (var match in matches) projects.Add(match.Cwd);
            var options = matches.Where(info => !Vm.Cards.Any(card => card.Id == info.Id)).ToArray();
            Choices.ItemsSource = options;
            PickerState.Text = options.Length > 0 ? "" : "No hay otros chats que coincidan.";
            if (options.Length > 0) Choices.SelectedIndex = 0;
        }
        catch (Exception error)
        {
            if (version == searchVersion) PickerState.Text = error.Message;
        }
    }

    private void SearchKey(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter)
        {
            e.Handled = true;
            ChooseChat(sender, e);
        }
        else if (sender == Search && e.Key == Key.Down && Choices.Items.Count > 0)
        {
            e.Handled = true;
            (Choices.ItemContainerGenerator.ContainerFromIndex(0) as ListBoxItem)?.Focus();
        }
    }

    private void ChoiceChanged(object sender, SelectionChangedEventArgs e) =>
        AddSelected.IsEnabled = Choices.SelectedItem is ChatInfo;

    private void DoubleChoose(object sender, MouseButtonEventArgs e)
    {
        if (ParentOf<ListBoxItem>(e.OriginalSource as DependencyObject) != null) ChooseChat(sender, e);
    }

    private async void ChooseChat(object sender, RoutedEventArgs e)
    {
        if (Choices.SelectedItem is ChatInfo info) await AddToGrid(() => Vm.AddAsync(info));
    }

    private async void NewChat(object sender, RoutedEventArgs e)
    {
        var picker = new OpenFolderDialog { Title = "Carpeta para la conversación" };
        if (Path.IsPathFullyQualified(Search.Text) && Directory.Exists(Search.Text)) picker.InitialDirectory = Search.Text;
        if (picker.ShowDialog(this) == true) await AddToGrid(() => Vm.CreateAsync(picker.FolderName));
    }

    private async Task AddToGrid(Func<Task> add)
    {
        if (adding || Vm.Cards.Count >= 6) return;
        adding = true;
        Overlay.IsEnabled = false;
        int initialCount = Vm.Cards.Count;
        try { await add(); }
        catch (Exception error) { PickerState.Text = error.Message; }
        finally
        {
            Overlay.IsEnabled = true;
            adding = false;
        }
        if (Vm.Cards.Count <= initialCount)
        {
            if (!string.IsNullOrWhiteSpace(Vm.Notice)) PickerState.Text = Vm.Notice;
            return;
        }
        ClosePicker();
        FocusCard(null);
        await Dispatcher.InvokeAsync(() => Part<TextBox>(Vm.Cards.Last(), "Composer")?.Focus(), DispatcherPriority.Loaded);
    }
}
