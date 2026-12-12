using System.Globalization;
using System.Windows;
using System.Windows.Data;
using System.Windows.Media;

namespace Envo;

public sealed class EmptyTextVisibility : IValueConverter
{
    public static EmptyTextVisibility Instance { get; } = new();
    public object Convert(object value, Type targetType, object parameter, CultureInfo culture) =>
        value is string { Length: 0 } ? Visibility.Visible : Visibility.Collapsed;
    public object ConvertBack(object value, Type targetType, object parameter, CultureInfo culture) =>
        Binding.DoNothing;
}

public sealed class TrendChart : FrameworkElement
{
    private static readonly Brush Line = Brush("#B9D6FF");
    private static readonly Brush Grid = Brush("#42E1EBFF");
    private static readonly Pen GridPen = new(Grid, 1);
    private static readonly Pen LinePen = new(Line, 2.5) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round, LineJoin = PenLineJoin.Round };
    private static readonly Typeface Typeface = new("Segoe UI");
    private (double Rate, DateTimeOffset At)[] values = [];

    internal void Update(IEnumerable<RunRecord> runs)
    {
        values = runs.Where(run => run is { Target: ScanTarget.Cloudflare, Success: true, Metric: not null })
            .Take(12).Reverse().Select(run => (run.Metric!.Value, run.Finished.ToLocalTime())).ToArray();
        InvalidateVisual();
    }

    protected override void OnRender(DrawingContext drawing)
    {
        double left = 7, right = Math.Max(left, ActualWidth - 8), top = 23, bottom = Math.Max(top, ActualHeight - 24);
        for (int index = 0; index < 4; index++)
        {
            double y = top + (bottom - top) * index / 3;
            drawing.DrawLine(GridPen, new(left, y), new(right, y));
        }
        if (values.Length == 0)
        {
            DrawText("Speed history", left, 0);
            DrawText("No measurements yet", left, bottom + 7);
            return;
        }

        double maximum = Math.Max(1, values.Max(value => value.Rate) * 1.15);
        var points = values.Select((value, index) => new Point(
            values.Length == 1 ? (left + right) / 2 : left + (right - left) * index / (values.Length - 1),
            bottom - (bottom - top) * value.Rate / maximum)).ToArray();
        if (points.Length > 1)
        {
            var shape = new StreamGeometry();
            using (var path = shape.Open())
            {
                path.BeginFigure(new Point(points[0].X, bottom), true, true);
                path.PolyLineTo(points, true, false);
                path.LineTo(new Point(points[^1].X, bottom), true, false);
            }
            drawing.DrawGeometry(new LinearGradientBrush(
                Color.FromArgb(94, 181, 217, 255), Color.FromArgb(6, 181, 217, 255), 90), null, shape);
            for (int index = 1; index < points.Length; index++)
                drawing.DrawLine(LinePen, points[index - 1], points[index]);
        }
        drawing.DrawEllipse(Brushes.White, null, points[^1], 4.5, 4.5);
        DrawText("Speed history", left, 0);
        DrawText(values[0].At.ToString("MMM d", CultureInfo.CurrentCulture), left, bottom + 7);
        if (values.Length > 1)
            DrawText(values[^1].At.ToString("MMM d", CultureInfo.CurrentCulture), right, bottom + 7, alignRight: true);

        void DrawText(string text, double x, double y, bool alignRight = false)
        {
            var formatted = new FormattedText(text, CultureInfo.CurrentCulture, FlowDirection.LeftToRight,
                Typeface, 11, Line, VisualTreeHelper.GetDpi(this).PixelsPerDip);
            drawing.DrawText(formatted, new Point(alignRight ? x - formatted.Width : x, y));
        }
    }

    private static Brush Brush(string value)
    {
        var brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(value));
        brush.Freeze();
        return brush;
    }
}
