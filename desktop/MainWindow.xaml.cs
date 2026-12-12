using System.ComponentModel;
using System.Diagnostics;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using WinForms = System.Windows.Forms;

namespace Envo;

public partial class MainWindow : Window
{
    private readonly Engine engine = new();
    private readonly LocalStore store;
    private readonly DispatcherTimer scheduler = new();
    private readonly WinForms.NotifyIcon tray;
    private readonly System.Drawing.Icon trayIcon;
    private readonly bool administrator = Engine.IsAdministrator;
    private ScanSettings settings;
    private List<RunRecord> recent;
    private CloudflareResult? cloudflare;
    private GitHubResult? github;
    private HostsEntry[] mappings = [];
    private CancellationTokenSource? scanCancellation;
    private Task? activeScan;
    private Task? hostsChange;
    private string page = "Overview";
    private string? latestDiagnostic;
    private bool quitting;
    private bool ready;

    public MainWindow() : this(null) { }

    internal MainWindow(string? dataDirectory)
    {
        store = new LocalStore(dataDirectory);
        (string File, Exception Error)? storageError = null;
        settings = Load<ScanSettings>("settings.json") ?? new();
        Select(settings.Language ?? InitialPreference);
        recent = Load<List<RunRecord>>("activity.json") ?? [];
        cloudflare = Load<CloudflareResult>("cloudflare.json");
        github = Load<GitHubResult>("github.json");
        Palette.Apply(settings.Theme);
        InitializeComponent();

        trayIcon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!)
            ?? (System.Drawing.Icon)System.Drawing.SystemIcons.Application.Clone();
        var menu = new WinForms.ContextMenuStrip();
        menu.Items.Add(Text("OpenEnvo"), null, (_, _) => ActivateFromTray()).Name = "OpenEnvo";
        menu.Items.Add(Text("RunScans"), null, async (_, _) => await StartScans([ScanTarget.Cloudflare, ScanTarget.GitHub])).Name = "RunScans";
        menu.Items.Add(Text("CancelScan"), null, (_, _) => scanCancellation?.Cancel()).Name = "CancelScan";
        menu.Items.Add(new WinForms.ToolStripSeparator());
        menu.Items.Add(Text("QuitEnvo"), null, async (_, _) => await QuitAsync()).Name = "QuitEnvo";
        tray = new WinForms.NotifyIcon { Icon = trayIcon, Text = App.DisplayName, ContextMenuStrip = menu };
        tray.DoubleClick += (_, _) => ActivateFromTray();
        scheduler.Tick += ScheduleTick;
        ActivityGrid.SelectionChanged += (_, _) => RenderActivityDetail();
        HostsGrid.SelectionChanged += (_, _) => UpdateActions();
        ready = true;
        PopulateSettings();
        Navigate("Overview");
        ApplyWindowLanguage();
        if (storageError is { } problem)
            Notice(Text("ReadFileError", problem.File), error: true, diagnostic: problem.Error.Message);

        T? Load<T>(string name) where T : class
        {
            try { return store.Read<T>(name); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Text.Json.JsonException or LocalizedError)
            {
                storageError = (name, error);
                return null;
            }
        }
    }

    internal void Start(bool startInTray)
    {
        tray.Visible = startInTray || settings.KeepInTray || AnyScheduled || settings.StartWithWindows;
        if (!startInTray) Show();
        ArmSchedule();
        UpdateStatus();
    }

    internal void ActivateFromTray()
    {
        if (quitting) return;
        if (!IsVisible) Show();
        if (WindowState == WindowState.Minimized) SystemCommands.RestoreWindow(this);
        Activate();
    }

    private bool AnyScheduled => settings.ScheduleCloudflare || settings.ScheduleGitHub;
    private bool Busy => scanCancellation is not null || hostsChange is not null;
    private DateTimeOffset Due(ScanTarget target)
    {
        var last = recent.FirstOrDefault(run => run.Target == target);
        return last?.Finished.AddMinutes(Math.Max(1, settings.IntervalMinutes)) ?? DateTimeOffset.MinValue;
    }

    private DateTimeOffset NextDue() =>
        Enum.GetValues<ScanTarget>().Where(settings.Scheduled).Select(Due).Min();

    private void ArmSchedule()
    {
        scheduler.Stop();
        if (quitting || Busy || !AnyScheduled) return;
        double wait = (NextDue() - DateTimeOffset.UtcNow).TotalSeconds;
        scheduler.Interval = TimeSpan.FromSeconds(Math.Clamp(wait, 1, 60));
        scheduler.Start();
    }

    private async void ScheduleTick(object? sender, EventArgs args)
    {
        scheduler.Stop();
        UpdateStatus();
        if (Busy || quitting) return;
        var targets = Enum.GetValues<ScanTarget>().Where(target =>
            settings.Scheduled(target) && Due(target) <= DateTimeOffset.UtcNow).OrderBy(Due).ToArray();
        if (targets.Length > 0)
            await StartScans(targets);
        else
            ArmSchedule();
    }

    private async Task StartScans(ScanTarget[] targets, ScanDepth? depth = null)
    {
        if (Busy || quitting) return;
        activeScan = RunScans(targets, settings, depth);
        await activeScan;
        activeScan = null;
        ArmSchedule();
    }

    private async Task RunScans(ScanTarget[] targets, ScanSettings options, ScanDepth? depth)
    {
        using var cancellation = new CancellationTokenSource();
        scanCancellation = cancellation;
        UpdateActions();
        var notes = new List<string>();
        var diagnostics = new List<string>();
        bool error = false;
        try
        {
            foreach (var target in targets)
            {
                var started = Stopwatch.StartNew();
                Notice(Text("StartingScan", target));
                UpdateStatus(target);
                var progress = new Progress<string>(value =>
                {
                    if (scanCancellation == cancellation && !cancellation.IsCancellationRequested)
                        Notice(ProgressText(target, value));
                });

                RunRecord record;
                try
                {
                    var arguments = options.Arguments(target, store.ReportPath(target), depth ?? options.Depth);
                    var json = await engine.RunAsync(arguments, cancellation.Token, progress);
                    record = ReadCompletedScan(target, json);
                    notes.Add($"{target} · {record.Summary}");
                }
                catch (OperationCanceledException) when (cancellation.IsCancellationRequested)
                {
                    // Advance the schedule for a canceled scheduled run so it does not restart immediately.
                    record = new RunRecord(target, DateTimeOffset.UtcNow, false, null, 0, 0,
                        started.Elapsed.TotalMilliseconds, "", Canceled: true);
                    Remember(record);
                    notes.Add(Text("TargetCanceled", target));
                    break;
                }
                catch (Exception exception)
                {
                    record = new RunRecord(target, DateTimeOffset.UtcNow, false, null, 0, 0,
                        started.Elapsed.TotalMilliseconds, exception.Message);
                    notes.Add($"{target} · {Explain(exception, "ScanFailed")}");
                    diagnostics.Add(exception.Message);
                    error = true;
                }

                Remember(record);
                if (!record.Success) error = true;
                if (!record.Success || !options.AutoApply || cancellation.IsCancellationRequested) continue;
                try
                {
                    var write = ProposedMappings(target);
                    var changed = await ApplyMappingsAsync(write, allowPrompt: false, cancellation.Token);
                    if (changed > 0) notes.Add(Text("MappingsUpdated", changed));
                }
                catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { break; }
                catch (Exception exception)
                {
                    notes.Add(Explain(exception, "HostsFailed"));
                    diagnostics.Add(exception.Message);
                    error = true;
                }
            }
        }
        catch (Exception exception)
        {
            notes.Add(Explain(exception, "ScanFailed"));
            diagnostics.Add(exception.Message);
            error = true;
        }
        finally
        {
            scanCancellation = null;
            Render();
            UpdateStatus();
            Notice(string.Join("  |  ", notes), error, string.Join(Environment.NewLine, diagnostics));
        }
    }

    private RunRecord ReadCompletedScan(ScanTarget target, string json)
    {
        if (target == ScanTarget.Cloudflare)
        {
            var result = LocalStore.Parse<CloudflareResult>(json);
            var selected = result.Selected;
            cloudflare = result;
            return new(target, LocalStore.Timestamp(result.MeasuredAtUnix), true, selected.DownloadMbps,
                result.HttpsVerified, result.Candidates, result.ElapsedMs,
                "", selected.Ip);
        }
        var output = LocalStore.Parse<GitHubResult>(json);
        github = output;
        int verified = output.Routes.Count(route => route.SelectedIp is not null);
        return new(target, LocalStore.Timestamp(output.MeasuredAtUnix), verified > 0, null,
            verified, output.Routes.Length, output.ElapsedMs, "");
    }

    private void Remember(RunRecord record)
    {
        recent.Insert(0, record);
        if (recent.Count > 40) recent.RemoveRange(40, recent.Count - 40);
        store.Write("activity.json", recent);
        Render();
    }

    private static string ProgressText(ScanTarget target, string progress)
    {
        var parts = progress.Split(':', 2);
        string count = parts.Length == 2 ? parts[1] : "";
        return parts[0] switch
        {
            "discovery" => Text("Discovering", target),
            "tcp" => Text("ScreeningIps", count),
            "https" => Text("VerifyingCloudflare", count),
            "download" => Text("MeasuringDownload", count),
            "confirm" => Text("ConfirmingCloudflare", count),
            "services" => Text("MeasuringGitHub", count),
            _ => Text("Measuring", target)
        };
    }

    private void Notice(string message, bool error = false, string? diagnostic = null)
    {
        StatusBanner.Visibility = message.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
        StatusMessage.Text = message;
        StatusMessage.SetResourceReference(TextBlock.ForegroundProperty, error ? "Danger" : "Text");
        ProgressBar.Visibility = scanCancellation is not null ? Visibility.Visible : Visibility.Collapsed;
        latestDiagnostic = diagnostic;
        CopyDiagnosticsButton.Visibility = Visible(scanCancellation is null && !string.IsNullOrWhiteSpace(diagnostic));
    }

    private void NoticeFailure(Exception error, string fallback) =>
        Notice(Explain(error, fallback), error: true, diagnostic: error.Message);

    private void CopyDiagnostics(object sender, RoutedEventArgs args)
    {
        if (latestDiagnostic is null) return;
        try
        {
            Clipboard.SetText(latestDiagnostic);
            Notice(Text("DiagnosticsCopied"));
        }
        catch (Exception error) { NoticeFailure(error, "ClipboardFailed"); }
    }

    private void UpdateStatus(ScanTarget? target = null)
    {
        SidebarStatus.Text = target is null ? Text(scanCancellation is null ? "ReadyToScan" : "ScanInProgress") : Text("Scanning", target);
        StatusDot.SetResourceReference(System.Windows.Shapes.Shape.FillProperty, scanCancellation is null ? "Positive" : "Accent");
        if (AnyScheduled)
        {
            var next = NextDue();
            SidebarSchedule.Text = next <= DateTimeOffset.UtcNow ? Text("ScanDue") : Text("NextScanAt", next.LocalDateTime);
        }
        else SidebarSchedule.Text = Text("ScheduleOff");
    }

    private async void RunCurrent(object sender, RoutedEventArgs args)
    {
        switch (page)
        {
            case "Settings": SaveSettings(); break;
            case "Hosts": await LoadHostsAsync(); break;
            case "Cloudflare": await StartScans([ScanTarget.Cloudflare]); break;
            case "GitHub": await StartScans([ScanTarget.GitHub]); break;
            default: await StartScans([ScanTarget.Cloudflare, ScanTarget.GitHub]); break;
        }
    }

    private async void RunFullScan(object sender, RoutedEventArgs args) =>
        await StartScans([ScanTarget.Cloudflare], ScanDepth.Full);

    private void CancelScan(object sender, RoutedEventArgs args) => scanCancellation?.Cancel();

    private void MinimizeWindow(object sender, RoutedEventArgs args) => SystemCommands.MinimizeWindow(this);
    private void MaximizeWindow(object sender, RoutedEventArgs args)
    {
        if (WindowState == WindowState.Maximized) SystemCommands.RestoreWindow(this);
        else SystemCommands.MaximizeWindow(this);
    }
    private void WindowStateChanged(object? sender, EventArgs args) =>
        MaximizeButton.Content = WindowState == WindowState.Maximized ? "\uE923" : "\uE922";

    private void CloseWindow(object sender, RoutedEventArgs args) => Close();
    private async void OnClosing(object? sender, CancelEventArgs args)
    {
        if (quitting) return;
        args.Cancel = true;
        if (settings.KeepInTray || AnyScheduled)
        {
            tray.Visible = true;
            Hide();
        }
        else await QuitAsync();
    }

    private Task QuitAsync() => ExitAsync();
    private async Task ExitAsync()
    {
        if (quitting) return;
        quitting = true;
        scheduler.Stop();
        scanCancellation?.Cancel();
        if (activeScan is not null) await activeScan;
        if (hostsChange is not null) await hostsChange;
        var menu = tray.ContextMenuStrip;
        tray.Dispose();
        menu?.Dispose();
        trayIcon.Dispose();
        Application.Current.Shutdown();
    }

    private void OnWindowKey(object sender, KeyEventArgs args)
    {
        if (args.Key == Key.Escape && scanCancellation is not null)
        {
            scanCancellation.Cancel();
            args.Handled = true;
        }
        else if (args.Key == Key.F5 && RunButton.IsEnabled && RunButton.IsVisible)
        {
            RunCurrent(RunButton, new RoutedEventArgs());
            args.Handled = true;
        }
    }
}
