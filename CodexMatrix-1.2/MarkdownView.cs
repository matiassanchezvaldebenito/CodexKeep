using System.Diagnostics;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;

namespace CodexMatrix;

/// <summary>
/// Retain only the measured size of offscreen messages. Keeping exact pixel heights
/// lets the history prepend turns without guessing offsets for tables or wrapped code.
/// </summary>
public sealed class MessageSlot : Decorator
{
    public static readonly DependencyProperty BodyTemplateProperty = DependencyProperty.Register(
        nameof(BodyTemplate), typeof(DataTemplate), typeof(MessageSlot),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsMeasure,
            (slot, _) => ((MessageSlot)slot).Reset()));
    public DataTemplate BodyTemplate
    {
        get => (DataTemplate)GetValue(BodyTemplateProperty);
        set => SetValue(BodyTemplateProperty, value);
    }

    private ScrollViewer? history;
    private double width = double.NaN;
    private Size measured;

    public MessageSlot()
    {
        DataContextChanged += (_, _) => Reset();
        Loaded += (_, _) =>
        {
            for (DependencyObject? p = VisualTreeHelper.GetParent(this); p != null; p = VisualTreeHelper.GetParent(p))
            {
                if (p is not ScrollViewer viewer) continue;
                history = viewer;
                viewer.ScrollChanged += Scrolled;
                UpdateChild();
                break;
            }
        };
        Unloaded += (_, _) =>
        {
            if (history != null) history.ScrollChanged -= Scrolled;
            history = null;
        };
    }

    private void Reset()
    {
        width = double.NaN;
        Child = null;
        InvalidateMeasure();
    }

    private ContentPresenter CreateBody() => new() { ContentTemplate = BodyTemplate, Content = DataContext };

    protected override Size MeasureOverride(Size constraint)
    {
        if (width != constraint.Width)
        {
            width = constraint.Width;
            Child ??= CreateBody();
        }
        if (Child != null) measured = base.MeasureOverride(constraint);
        return measured;
    }

    private void Scrolled(object sender, ScrollChangedEventArgs e)
    {
        if (e.OriginalSource == history) UpdateChild();
    }

    private void UpdateChild()
    {
        if (history == null || !history.IsAncestorOf(this)) return;
        const double buffer = 96;
        double y = TranslatePoint(new Point(), history).Y;
        if (y + ActualHeight >= -buffer && y <= history.ActualHeight + buffer)
            Child ??= CreateBody();
        else if (!IsKeyboardFocusWithin && !IsMouseCaptureWithin)
            Child = null;
    }
}

/// <summary>Render a small Markdown subset with native elements. Never load external content or parse markup as XAML.</summary>
public sealed class MarkdownView : RichTextBox
{
    public static readonly DependencyProperty SourceTextProperty = DependencyProperty.Register(
        nameof(SourceText), typeof(string), typeof(MarkdownView), new PropertyMetadata("", (view, e) =>
            ((MarkdownView)view).Render(e.NewValue as string ?? "")));
    public string SourceText { get => (string)GetValue(SourceTextProperty); set => SetValue(SourceTextProperty, value); }

    private static readonly FontFamily Mono = new("Consolas");
    private static readonly Brush Code = ColorBrush(23, 29, 40);
    private static readonly Brush Blue = ColorBrush(164, 201, 255);
    private static readonly Brush Line = ColorBrush(65, 76, 95);
    private static readonly Regex Token = new(
        @"`([^`]+)`|\*\*([^*]+)\*\*|\[([^\]]+)\]\(([^\s)]+)\)",
        RegexOptions.NonBacktracking);
    private static readonly Regex Divider = new(@"^:?-{2,}:?$", RegexOptions.NonBacktracking);

    public MarkdownView()
    {
        IsReadOnly = true;
        IsDocumentEnabled = true;
        IsUndoEnabled = IsTabStop = AllowDrop = false;
        VerticalScrollBarVisibility = HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled;
        Background = Brushes.Transparent;
        Foreground = ColorBrush(237, 242, 251);
        BorderThickness = Padding = new Thickness(0);
    }

    private static Brush ColorBrush(byte r, byte g, byte b)
    {
        var brush = new SolidColorBrush(Color.FromRgb(r, g, b));
        brush.Freeze();
        return brush;
    }

    private void Render(string text)
    {
        var doc = new FlowDocument { PagePadding = new Thickness(0), FontFamily = new FontFamily("Segoe UI"),
            FontSize = 14, Foreground = Foreground, TextAlignment = TextAlignment.Left };
        // Large logs should stay selectable without building thousands of controls.
        if (text.Length > 48000 || text.Count(c => c == '\n') > 500)
        {
            doc.Blocks.Add(new Paragraph(new Run(text)));
            Document = doc;
            return;
        }
        string[] lines = text.ReplaceLineEndings("\n").Split('\n');
        bool gap = false;
        for (int i = 0; i < lines.Length; i++)
        {
            string line = lines[i].TrimEnd();
            if (line.Length == 0) { gap = true; continue; }
            Block block;
            if (line.StartsWith("```", StringComparison.Ordinal))
            {
                int start = ++i;
                while (i < lines.Length && !lines[i].StartsWith("```", StringComparison.Ordinal)) i++;
                block = new Paragraph(new Run(string.Join("\n", lines, start, i - start))) {
                    Background = Code, FontFamily = Mono, FontSize = 13, Padding = new Thickness(8)
                };
            }
            else if (i + 1 < lines.Length && IsTable(line, lines[i + 1]))
            {
                var table = new Table { CellSpacing = 0 };
                var rows = new TableRowGroup();
                table.RowGroups.Add(rows);
                AddRow(rows, line, true);
                i++;
                while (i + 1 < lines.Length && lines[i + 1].Contains('|')) AddRow(rows, lines[++i], false);
                block = table;
            }
            else
            {
                var p = new Paragraph();
                int level = line.TakeWhile(c => c == '#').Count();
                if (level is > 0 and <= 6 && line.Length > level && line[level] == ' ')
                {
                    p.FontSize = level < 3 ? 16 : 14;
                    p.FontWeight = FontWeights.SemiBold;
                    line = line[(level + 1)..];
                }
                else if (line.StartsWith("- ") || line.StartsWith("* ")) line = "•  " + line[2..];
                AddText(p, line);
                block = p;
            }
            block.Margin = new Thickness(0, gap ? 7 : 1, 0, 0);
            gap = false;
            doc.Blocks.Add(block);
        }
        Document = doc;
    }

    private static string[] Cells(string row) => row.Trim().Trim('|').Split('|', StringSplitOptions.TrimEntries);

    private static bool IsTable(string header, string divider)
    {
        if (!header.Contains('|') || !divider.Contains('|')) return false;
        var cells = Cells(divider);
        return cells.Length is >= 1 and <= 10 && cells.Length == Cells(header).Length && cells.All(s => Divider.IsMatch(s));
    }

    private static void AddRow(TableRowGroup rows, string line, bool header)
    {
        var row = new TableRow();
        rows.Rows.Add(row);
        if (header) { row.FontWeight = FontWeights.SemiBold; row.Background = Code; }
        var values = Cells(line);
        if (values.Length > 10) values = [line];
        foreach (string value in values)
        {
            var p = new Paragraph { Margin = new Thickness(0) };
            AddText(p, value);
            row.Cells.Add(new TableCell(p) { Padding = new Thickness(5, 3, 5, 3), BorderBrush = Line,
                BorderThickness = new Thickness(0, 0, 0, 1), FontSize = 13 });
        }
    }

    private static void AddText(Paragraph p, string line)
    {
        int offset = 0;
        foreach (Match match in Token.Matches(line))
        {
            if (match.Index > offset) p.Inlines.Add(new Run(line[offset..match.Index]));
            var g = match.Groups;
            if (g[1].Success) p.Inlines.Add(new Run(g[1].Value) { FontFamily = Mono, Background = Code, Foreground = Blue });
            else if (g[2].Success) p.Inlines.Add(new Bold(new Run(g[2].Value)));
            else if (Uri.TryCreate(g[4].Value, UriKind.Absolute, out var uri) &&
                     uri.Scheme is "http" or "https" && uri.Host.Length > 0 && uri.UserInfo.Length == 0)
            {
                var link = new Hyperlink(new Run(g[3].Value)) { ToolTip = uri.AbsoluteUri, Foreground = Blue };
                link.Click += (_, _) => OpenLink(uri);
                p.Inlines.Add(link);
            }
            else p.Inlines.Add(new Run(match.Value));
            offset = match.Index + match.Length;
        }
        if (offset < line.Length) p.Inlines.Add(new Run(line[offset..]));
    }

    private static void OpenLink(Uri uri)
    {
        if (MessageBox.Show(uri.AbsoluteUri, "¿Abrir en el navegador?", MessageBoxButton.YesNo,
                MessageBoxImage.Question, MessageBoxResult.No) != MessageBoxResult.Yes) return;
        try { Process.Start(new ProcessStartInfo(uri.AbsoluteUri) { UseShellExecute = true }); }
        catch (System.ComponentModel.Win32Exception ex) { MessageBox.Show(ex.Message, "No se pudo abrir el enlace"); }
    }
}
