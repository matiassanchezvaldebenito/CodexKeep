using System.Windows;
using System.Windows.Controls;

namespace CodexMatrix;

/// <summary>Preserves chat order while filling both rows, even with three or five chats.</summary>
public sealed class MatrixPanel : Panel
{
    internal static int Columns(int count, double width) => width switch
    {
        < 660 => 1,
        >= 990 when count >= 5 => 3,
        _ => 2
    };
    protected override Size MeasureOverride(Size availableSize)
    {
        var cells = Layout(availableSize);
        int index = 0;
        foreach (UIElement child in InternalChildren)
        {
            if (child.Visibility == Visibility.Collapsed) continue;
            child.Measure(cells[index++].Size);
        }
        return availableSize;
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        var cells = Layout(finalSize);
        int index = 0;
        foreach (UIElement child in InternalChildren)
        {
            if (child.Visibility == Visibility.Collapsed) continue;
            child.Arrange(cells[index++]);
        }
        return finalSize;
    }

    private Rect[] Layout(Size size)
    {
        int count = InternalChildren.Cast<UIElement>().Count(child => child.Visibility != Visibility.Collapsed);
        var cells = new Rect[count];
        if (count == 0) return cells;
        double width = size.Width;
        double height = size.Height;
        if (count == 3 && width >= 660)
        {
            cells[0] = new Rect(0, 0, width / 2, height);
            cells[1] = new Rect(width / 2, 0, width / 2, height / 2);
            cells[2] = new Rect(width / 2, height / 2, width / 2, height / 2);
            return cells;
        }

        int columns = Columns(count, width);
        int rows = (count + columns - 1) / columns;
        double rowHeight = height / rows;
        for (int index = 0; index < count; index++)
        {
            int row = index / columns;
            int inRow = Math.Min(columns, count - row * columns);
            double cellWidth = width / inRow;
            cells[index] = new Rect(index % columns * cellWidth, row * rowHeight, cellWidth, rowHeight);
        }
        return cells;
    }
}
