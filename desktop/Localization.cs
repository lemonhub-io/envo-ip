using System.ComponentModel;
using System.Globalization;
using System.Resources;
using System.Windows.Data;
using System.Windows.Markup;
using Microsoft.Win32;

namespace Envo;

public sealed class Localization : INotifyPropertyChanged
{
    private static readonly CultureInfo WindowsLanguage = CultureInfo.CurrentUICulture;
    private static readonly CultureInfo Chinese = CultureInfo.GetCultureInfo("zh-CN");
    private static readonly CultureInfo English = CultureInfo.GetCultureInfo("en-US");
    private static readonly ResourceManager Resources = new("Envo.Strings", typeof(Localization).Assembly);
    public static Localization Current { get; } = new();
    public static CultureInfo Culture { get; private set; } = Detect("System");
    public static string Language => Culture.Name;

    public event PropertyChangedEventHandler? PropertyChanged;

    public string this[string key] => Text(key);

    internal static string InitialPreference =>
        Registry.GetValue(@"HKEY_CURRENT_USER\Software\Envo", "InstallerLanguage", null) switch
        {
            "chinesesimplified" => "zh-CN",
            "english" => "en-US",
            _ => "System"
        };

    public static bool Select(string? preference)
    {
        var next = Detect(preference);
        if (next == Culture) return false;
        Culture = next;
        Current.PropertyChanged?.Invoke(Current, new PropertyChangedEventArgs("Item[]"));
        return true;
    }

    public static string Text(string key, params object[] args)
    {
        var value = Resources.GetString(key, Culture) ?? throw new MissingManifestResourceException(key);
        return args.Length == 0 ? value : string.Format(Culture, value, args);
    }

    internal static void VerifyChineseResources()
    {
        var chinese = Resources.GetResourceSet(Chinese, createIfNotExists: true, tryParents: false)
            ?? throw new MissingManifestResourceException(Chinese.Name);
        var neutral = Resources.GetResourceSet(CultureInfo.InvariantCulture, createIfNotExists: true, tryParents: false)!;
        foreach (System.Collections.DictionaryEntry entry in neutral)
            if (chinese.GetString((string)entry.Key) is not { Length: > 0 })
                throw new MissingManifestResourceException((string)entry.Key);
    }

    internal static string Explain(Exception error, string fallback) => error switch
    {
        LocalizedError => error.Message,
        EngineFailure failure => ExplainEngine(failure.Diagnostic, fallback),
        UnauthorizedAccessException => Text("PermissionDenied"),
        _ => Text(fallback)
    };

    internal static string ExplainEngine(string diagnostic, string fallback)
    {
        if (diagnostic.Contains("no TCP candidate", StringComparison.OrdinalIgnoreCase) ||
            diagnostic.Contains("none of", StringComparison.OrdinalIgnoreCase) &&
            diagnostic.Contains("verified the HTTPS target", StringComparison.OrdinalIgnoreCase))
            return Text("NoVerifiedRoutes");
        foreach (var (fragment, key) in EngineMessages)
            if (diagnostic.Contains(fragment, StringComparison.OrdinalIgnoreCase))
                return Text(key);
        return Text(fallback);
    }

    private static CultureInfo Detect(string? preference) => preference switch
    {
        "zh-CN" => Chinese,
        "en-US" => English,
        _ => WindowsLanguage.TwoLetterISOLanguageName == "zh" ? Chinese : English
    };

    private static readonly (string Fragment, string Key)[] EngineMessages =
    [
        ("hostname already has", "UnmanagedConflict"),
        ("already has a mapping outside", "UnmanagedConflict"),
        ("could not lock hosts file", "HostsLocked"),
        ("Windows OpenSSH Client optional feature", "OpenSshMissing"),
        ("outside GitHub service domains", "UnsupportedGitHubDomain"),
        ("remain after excluding Gist", "NoGitHubAfterGist"),
        ("every seed must name a selected", "UnselectedSeed"),
        ("no download completed", "DownloadFailed"),
        ("timed out", "NetworkTimedOut"),
        ("certificate", "TlsFailed"),
        ("permission denied", "PermissionDenied"),
        ("access is denied", "PermissionDenied"),
    ];
}

[MarkupExtensionReturnType(typeof(BindingExpression))]
public sealed class LExtension(string key) : MarkupExtension
{
    public override object ProvideValue(IServiceProvider serviceProvider) =>
        new Binding($"[{key}]") { Source = Localization.Current, Mode = BindingMode.OneWay }.ProvideValue(serviceProvider);
}

internal sealed class LocalizedError(string key, params object[] args) : Exception
{
    public override string Message => Localization.Text(key, args);
}

internal sealed class EngineFailure(int exitCode, string diagnostic) : IOException
{
    public string Diagnostic { get; } = diagnostic;
    public override string Message => diagnostic.Length > 0 ? diagnostic : Localization.Text("EngineExit", exitCode);
}
