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
        (PageTitle.Text, PageSubtitle.Text, RunButton.Content) = page switch
        {
            "Cloudflare" => ("Cloudflare routes", "Compare verified edge routes from this network", "Run scan"),
            "GitHub" => ("GitHub routes", "Find a verified address for each GitHub service", "Run scan"),
            "Hosts" => ("Hosts", "Review or remove addresses applied by Envo", "Refresh"),
            "Settings" => ("Settings", "Configure scans, automation and appearance", "Save settings"),
            _ => ("Network overview", "Measure and improve the routes from this PC", "Run scans")
        };
        if (!Busy) Notice("");
        PageScroll.ScrollToTop();
        RouteFilter.Clear();
        Render();
        if (page == "Hosts") _ = LoadHostsAsync();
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
            HeroValue.Text = $"{selected.DownloadMbps:0.0}";
            HeroUnit.Visibility = Visibility.Visible;
            string pop = selected.Colos.Length > 0 ? $"  ·  {string.Join(", ", selected.Colos)}" : "";
            HeroDetail.Text = $"{selected.Ip}{pop}";
            HeroUpdate.Text = $"Measured {LocalStore.Timestamp(cf.MeasuredAtUnix).LocalDateTime:g}";
            CloudflareOverview.Text = $"{selected.HttpsLatencyMs:0} ms HTTPS";
            CloudflareOverviewDetail.Text = $"{cf.HttpsVerified:N0} verified of {cf.Candidates:N0} candidates";
        }
        else HeroUnit.Visibility = Visibility.Collapsed;

        if (github is { } gh)
        {
            var confirmed = gh.Routes.Where(route => route.SelectedIp is not null).ToArray();
            GitHubOverview.Text = $"{confirmed.Length} / {gh.Routes.Length} verified";
            int improved = confirmed.Count(route => route.Decision == "confirmed_gain");
            int fallback = confirmed.Count(route => route.Decision is "verified_fallback" or "reference_unreliable");
            GitHubOverviewDetail.Text = $"{improved} faster  ·  {fallback} verified fallback";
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
        ActivityDetail.Text = record?.Detail ?? "";
        ActivityDetail.Visibility = Visible(record is not null);
    }

    private void RenderRoutes()
    {
        if (page is not ("Cloudflare" or "GitHub")) return;
        bool isCloudflare = page == "Cloudflare";
        RouteNameColumn.Visibility = Visible(!isCloudflare);
        RouteNameColumn.Header = "Service hostname";
        RouteAddressColumn.Header = isCloudflare ? "IP address" : "Selected IP";
        RouteLocationColumn.Visibility = Visible(isCloudflare);
        FullScanButton.Visibility = Visible(isCloudflare);
        routeRows = [];
        if (isCloudflare && cloudflare is { } cf)
        {
            var picked = cf.Selected;
            RouteHeadline.Text = $"{picked.DownloadMbps:0.0} Mbps  ·  {picked.Ip}";
            string screening = cf.Screening.Mode switch
            {
                "history" => $"Adaptive screening  ·  {cf.Screening.Skipped:N0} subnets deferred",
                "fallback" => "Broad screening after adaptive fallback",
                _ => $"{cf.Candidates:N0} sampled IPs"
            };
            RouteSummary.Text = $"{screening}  ·  {cf.HttpsVerified:N0} HTTPS verified  ·  {cf.ElapsedMs / 1000:0.0} s  ·  {new Uri(cf.Origin).IdnHost}";
            routeRows = cf.Results.Select(row => new RouteRow(
                row.Ip, row.Ip, row.DownloadMbps, row.HttpsLatencyMs,
                row.Colos.Length > 0 ? string.Join(", ", row.Colos) : "—",
                row.Ip == cf.SelectedIp ? "Selected" : row.Ip == cf.BestIp ? "Fastest measured" : "Verified",
                $"{row.TcpLatencyMs:0} ms TCP  ·  {row.TtfbMs:0} ms first byte  ·  {row.DownloadSuccesses}/{row.DownloadAttempts} downloads",
                row.Ip == cf.SelectedIp ? cf.Selection.ReferenceIp : null,
                row.Ip == cf.SelectedIp ? cf.Selection.MedianPairedGainPercent : null,
                row.Ip == cf.SelectedIp)).ToArray();
        }
        else if (!isCloudflare && github is { } gh)
        {
            int verified = gh.Routes.Count(row => row.SelectedIp is not null);
            RouteHeadline.Text = $"{verified} of {gh.Routes.Length} services verified";
            RouteSummary.Text = $"{gh.ElapsedMs / 1000:0.0} s  ·  {LocalStore.Timestamp(gh.MeasuredAtUnix).LocalDateTime:g}";
            if (gh.MetaError is not null) RouteSummary.Text += "  ·  GitHub Meta unavailable";
            routeRows = gh.Routes.Select(row => new RouteRow(
                row.Domain, row.SelectedIp ?? "—", row.SelectedMbps, row.SelectedMs, "",
                Decision(row.Decision, row.SelectedIp),
                string.Join("  ·  ", new[] { $"{row.Verified}/{row.Candidates} IPs verified", row.FirstError }.Where(text => text is not null)),
                row.ReferenceIp, row.PairedGainPercent, row.HostsEligible)).ToArray();
        }
        else
        {
            RouteHeadline.Text = "Ready to measure";
            RouteSummary.Text = isCloudflare ? "Rank addresses by throughput and paired confirmation" : "Check HTTPS, Git, content delivery and SSH routes";
        }
        UpdateRouteFilter();
    }

    private static string Decision(string decision, string? address) => decision switch
    {
        "confirmed_gain" => "Faster route",
        "verified_fallback" or "reference_unreliable" => "Verified fallback",
        "ssh22_compatibility" => "SSH guard",
        _ => address is null ? "Unavailable" : "Reference kept"
    };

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
            ?? visible.FirstOrDefault(row => row.State == "Selected") ?? visible.FirstOrDefault();
        RoutesGrid.Visibility = Visible(visible.Length > 0);
        RoutesEmpty.Visibility = Visible(visible.Length == 0);
        RoutesEmpty.Text = routeRows.Length > 0 ? "No matching routes" : "Run a scan to see results";
        UpdateActions();
    }

    private void SelectedRouteChanged(object sender, SelectionChangedEventArgs args)
    {
        if (!ready) return;
        RouteDetail.Text = (RoutesGrid.SelectedItem as RouteRow)?.DetailText ?? "";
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
            Notice("IP address copied");
        }
        catch (Exception error) { Notice(error.Message, error: true); }
    }

    private void ExportReport(object sender, RoutedEventArgs args)
    {
        var target = page == "Cloudflare" ? ScanTarget.Cloudflare : ScanTarget.GitHub;
        var dialog = new SaveFileDialog
        {
            Filter = "JSON report (*.json)|*.json",
            FileName = $"envo-{target.ToString().ToLowerInvariant()}.json"
        };
        if (dialog.ShowDialog(this) != true) return;
        try
        {
            File.Copy(store.ReportPath(target), dialog.FileName, overwrite: true);
            Notice("Report exported");
        }
        catch (Exception error) { Notice(error.Message, error: true); }
    }

    private static Visibility Visible(bool value) => value ? Visibility.Visible : Visibility.Collapsed;
}
