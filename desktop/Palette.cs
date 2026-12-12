using System.Windows;
using System.Windows.Media;
using Microsoft.Win32;

namespace Envo;

internal static class Palette
{
    public static void Apply(string theme)
    {
        bool dark = theme == "Dark" || theme == "System" &&
            Registry.GetValue(@"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                "AppsUseLightTheme", 1) is 0;
        var resources = Application.Current.Resources;
        foreach (var (key, day, night) in Colors)
        {
            var brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(dark ? night : day));
            brush.Freeze();
            resources[key] = brush;
        }
    }

    private static readonly (string, string, string)[] Colors =
    [
        ("Canvas",   "#F5F7FB", "#141A26"), ("Sidebar", "#ECF0F7", "#1A2231"),
        ("Surface",  "#FFFFFF", "#202A3A"), ("Raised",  "#F1F4FA", "#283449"),
        ("Stroke",   "#E3E8F1", "#354258"), ("Text",    "#162236", "#EDF2FF"),
        ("Muted",    "#52627A", "#AAB8D0"), ("Accent",  "#355BE0", "#A9BEFF"),
        ("AccentFill","#345DED","#365DE4"), ("AccentSoft","#DEE7FF","#313F66"),
        ("Positive", "#11775D", "#7DDBBD"), ("Danger",  "#AD3D43", "#FF9EA6"),
        ("Hover",    "#E6ECF8", "#2B384E"),
    ];
}
