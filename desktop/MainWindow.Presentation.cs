using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Microsoft.Win32;

namespace Envo;

public partial class MainWindow
{
    private RouteRow[] routeRows = [];
    private bool hostsReadActive;

    private void ChoosePage(object sender, RoutedEventArgs args) =>
        Navigate((string)((RadioButton)sender).Tag);

    private void OpenPage(object sender, RoutedEventArgs args) =>
        Navigate((string)((Button)sender).Tag);

    private void Navigate(string destination)
    {
        page = destination;
        OverviewPage.Visibility = Visible(page == "Overview");
        RoutesPage.Visibility = Visible(page is "Cloudflare" or "GitHub");
        HostsPage.Visibility = Visible(page == "Hosts");
        SettingsPage.Visibility = Visible(page == "Settings");
        NavOverview.IsChecked = page == "Overview";
        NavCloudflare.IsChecked = page == "Cloudflare";
        NavGitHub.IsChecked = page == "GitHub";
        NavHosts.IsChecked = page == "Hosts";
        NavSettings.IsChecked = page == "Settings";
        RenderPageHeader();
        if (!Busy) Notice("");
        PageScroll.ScrollToTop();
        RouteFilter.Clear();
        Render();
        if (page == "Hosts") _ = LoadHostsAsync();
    }

    private void RenderPageHeader()
    {
        var (title, subtitle, action) = page switch
        {
            "Cloudflare" => ("CloudflareRoutes", "CloudflareSubtitle", "RunScan"),
            "GitHub" => ("GitHubRoutes", "GitHubSubtitle", "RunScan"),
            "Hosts" => ("Hosts", "HostsSubtitle", "Refresh"),
            "Settings" => ("Settings", "SettingsSubtitle", "SaveSettings"),
            _ => ("NetworkOverview", "OverviewSubtitle", "RunScans")
        };
        (PageTitle.Text, PageSubtitle.Text, RunButton.Content) = (Text(title), Text(subtitle), Text(action));
    }

    private void Render()
    {
        RenderOverview();
        RenderRoutes();
        UpdateActions();
    }

    private void RenderOverview()
    {
        if (cloudflare is { } cf)
        {
            var selected = cf.Selected;
            HeroValue.Text = selected.DownloadMbps.ToString("0.0", Culture);
            HeroUnit.Visibility = Visibility.Visible;
            string pop = selected.Colos.Length > 0 ? $"  ·  {string.Join(", ", selected.Colos)}" : "";
            HeroDetail.Text = $"{selected.Ip}{pop}";
            HeroUpdate.Text = Text("MeasuredAt", LocalStore.Timestamp(cf.MeasuredAtUnix).LocalDateTime);
            CloudflareOverview.Text = Text("HttpsLatency", selected.HttpsLatencyMs);
            CloudflareOverviewDetail.Text = cf.Locale is { Optimization: "china" }
                ? string.Join("  ·  ", Text("VerifiedCandidates", cf.HttpsVerified, cf.Candidates), Text("ChinaOptimization"))
                : Text("VerifiedCandidates", cf.HttpsVerified, cf.Candidates);
        }
        else HeroUnit.Visibility = Visibility.Collapsed;

        if (github is { } gh)
        {
            var confirmed = gh.Routes.Where(route => route.SelectedIp is not null).ToArray();
            GitHubOverview.Text = Text("VerifiedFraction", confirmed.Length, gh.Routes.Length);
            int improved = confirmed.Count(route => route.Decision == "confirmed_gain");
            int fallback = confirmed.Count(route => route.Decision is "verified_fallback" or "reference_unreliable");
            GitHubOverviewDetail.Text = Text("FasterAndFallback", improved, fallback);
        }

        Trend.Update(recent);
        var selectedRun = ActivityGrid.SelectedItem as RunRecord;
        ActivityGrid.ItemsSource = recent.ToArray();
        ActivityGrid.SelectedItem = selectedRun;
        ActivityGrid.Visibility = Visible(recent.Count > 0);
        ActivityEmpty.Visibility = Visible(recent.Count == 0);
        RenderActivityDetail();
    }

    private void RenderActivityDetail()
    {
        var record = ActivityGrid.SelectedItem as RunRecord;
        ActivityDetail.Text = record?.Summary ?? "";
        ActivityDetail.ToolTip = record?.Diagnostic;
        ActivityDetail.Visibility = Visible(record is not null);
    }

    private void RenderRoutes()
    {
        if (page is not ("Cloudflare" or "GitHub")) return;
        bool isCloudflare = page == "Cloudflare";
        RouteNameColumn.Visibility = Visible(!isCloudflare);
        RouteNameColumn.Header = Text("ServiceHostname");
        RouteAddressColumn.Header = Text(isCloudflare ? "IpAddress" : "SelectedIp");
        RouteLocationColumn.Visibility = Visible(isCloudflare);
        FullScanButton.Visibility = Visible(isCloudflare);
        routeRows = [];
        if (isCloudflare && cloudflare is { } cf)
        {
            var picked = cf.Selected;
            RouteHeadline.Text = Text("DownloadVia", picked.DownloadMbps, picked.Ip);
            string screening = cf.Screening.Mode switch
            {
                "history" => Text("AdaptiveScreening", cf.Screening.Skipped),
                "recovery" => Text("ScreeningRecovery"),
                _ => Text("SampledIps", cf.Candidates)
            };
            var summary = new List<string>
            {
                screening,
                Text("HttpsVerified", cf.HttpsVerified),
                Text("Seconds", cf.ElapsedMs / 1000),
                new Uri(cf.Origin).IdnHost
            };
            if (cf.Locale is { Optimization: "china" }) summary.Add(Text("ChinaOptimization"));
            RouteSummary.Text = string.Join("  ·  ", summary);
            routeRows = cf.Results.Select(row => new RouteRow(
                row.Ip, row.Ip, row.DownloadMbps, row.HttpsLatencyMs,
                row.Colos.Length > 0 ? string.Join(", ", row.Colos) : "—",
                Text(row.Ip == cf.SelectedIp ? "Selected" : row.Ip == cf.BestIp ? "FastestMeasured" : "Verified"),
                Text("CloudflareRouteDetail", row.TcpLatencyMs, row.TtfbMs, row.DownloadSuccesses, row.DownloadAttempts),
                row.Ip == cf.SelectedIp ? cf.Selection.ReferenceIp : null,
                row.Ip == cf.SelectedIp ? cf.Selection.MedianPairedGainPercent : null,
                row.Ip == cf.SelectedIp)).ToArray();
        }
        else if (!isCloudflare && github is { } gh)
        {
            int verified = gh.Routes.Count(row => row.SelectedIp is not null);
            RouteHeadline.Text = Text("GitHubVerified", verified, gh.Routes.Length);
            RouteSummary.Text = string.Join("  ·  ", Text("Seconds", gh.ElapsedMs / 1000), Text("MeasuredAt", LocalStore.Timestamp(gh.MeasuredAtUnix).LocalDateTime));
            if (gh.MetaError is not null) RouteSummary.Text += "  ·  " + Text("MissingGitHubMeta");
            routeRows = gh.Routes.Select(row => new RouteRow(
                row.Domain, row.SelectedIp ?? "—", row.SelectedMbps, row.SelectedMs, "",
                Decision(row.Decision, row.SelectedIp),
                Text("GitHubRouteCount", row.Verified, row.Candidates),
                row.ReferenceIp, row.PairedGainPercent, row.HostsEligible, row.FirstError)).ToArray();
        }
        else
        {
            RouteHeadline.Text = Text("ReadyToMeasure");
            RouteSummary.Text = Text(isCloudflare ? "CloudflareRankHelp" : "GitHubRankHelp");
        }
        UpdateRouteFilter();
    }

    private static string Decision(string decision, string? address) => Text(decision switch
    {
        "confirmed_gain" => "FasterRoute",
        "verified_fallback" or "reference_unreliable" => "VerifiedFallback",
        "ssh22_compatibility" => "SshGuard",
        _ => address is null ? "Unavailable" : "ReferenceKept"
    });

    private void FilterChanged(object sender, TextChangedEventArgs args)
    {
        if (ready) UpdateRouteFilter();
    }

    private void UpdateRouteFilter()
    {
        var prior = RoutesGrid.SelectedItem as RouteRow;
        var filter = RouteFilter.Text.Trim();
        var visible = routeRows.Where(row => filter.Length == 0 ||
            row.Name.Contains(filter, StringComparison.OrdinalIgnoreCase) ||
            row.Address.Contains(filter, StringComparison.OrdinalIgnoreCase) ||
            row.Location.Contains(filter, StringComparison.OrdinalIgnoreCase) ||
            row.State.Contains(filter, StringComparison.OrdinalIgnoreCase)).ToArray();
        RoutesGrid.ItemsSource = visible;
        RoutesGrid.SelectedItem = visible.FirstOrDefault(row => row.Name == prior?.Name)
            ?? visible.FirstOrDefault(row => page == "Cloudflare" && row.Address == cloudflare?.SelectedIp) ?? visible.FirstOrDefault();
        RoutesGrid.Visibility = Visible(visible.Length > 0);
        RoutesEmpty.Visibility = Visible(visible.Length == 0);
        RoutesEmpty.Text = Text(routeRows.Length > 0 ? "NoMatchingRoutes" : "ScanToSeeResults");
        UpdateActions();
    }

    private void SelectedRouteChanged(object sender, SelectionChangedEventArgs args)
    {
        if (!ready) return;
        var route = RoutesGrid.SelectedItem as RouteRow;
        RouteDetail.Text = route?.DetailText ?? "";
        RouteDetail.ToolTip = route?.Diagnostic;
        UpdateActions();
    }

    private void UpdateActions()
    {
        if (!ready) return;
        RunButton.IsEnabled = !Busy && (page != "Hosts" || !hostsReadActive);
        CancelButton.Visibility = Visible(scanCancellation is not null && !scanCancellation.IsCancellationRequested);
        FullScanButton.IsEnabled = !Busy;
        CopyButton.IsEnabled = RoutesGrid.SelectedItem is RouteRow { Address: not "—" };
        ExportButton.IsEnabled = routeRows.Length > 0;
        ApplyButton.IsEnabled = !Busy && routeRows.Any(row => row.Eligible);
        ClearSelectedButton.IsEnabled = !Busy && !hostsReadActive && HostsGrid.SelectedItems.Count > 0;
        ClearAllButton.IsEnabled = !Busy && !hostsReadActive && mappings.Length > 0;
        RunAsAdminButton.Visibility = Visible(!administrator);
        RunAsAdminButton.IsEnabled = !Busy;
    }

    private void CopyRoute(object sender, RoutedEventArgs args)
    {
        if (RoutesGrid.SelectedItem is not RouteRow { Address: not "—" } route) return;
        try
        {
            Clipboard.SetText(route.Address);
            Notice(Text("IpCopied"));
        }
        catch (Exception error) { NoticeFailure(error, "ClipboardFailed"); }
    }

    private void ExportReport(object sender, RoutedEventArgs args)
    {
        var target = page == "Cloudflare" ? ScanTarget.Cloudflare : ScanTarget.GitHub;
        var dialog = new SaveFileDialog
        {
            Title = Text("ExportJson"),
            Filter = Text("JsonFiles"),
            FileName = $"envo-{target.ToString().ToLowerInvariant()}.json"
        };
        if (dialog.ShowDialog(this) != true) return;
        try
        {
            File.Copy(store.ReportPath(target), dialog.FileName, overwrite: true);
            Notice(Text("ReportExported"));
        }
        catch (Exception error) { NoticeFailure(error, "ExportFailed"); }
    }

    private static Visibility Visible(bool value) => value ? Visibility.Visible : Visibility.Collapsed;
}
