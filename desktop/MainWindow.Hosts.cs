using System.ComponentModel;
using System.Windows;

namespace Envo;

public partial class MainWindow
{
    private HostsEntry[] ProposedMappings(ScanTarget target)
    {
        if (target == ScanTarget.Cloudflare && cloudflare is { } cf)
            return [new HostsEntry(new Uri(cf.Origin).IdnHost, cf.SelectedIp)];
        if (target == ScanTarget.GitHub && github is { } gh)
            return gh.Routes.Where(row => row is { HostsEligible: true, SelectedIp: not null })
                .Select(row => new HostsEntry(row.Domain, row.SelectedIp!)).ToArray();
        return [];
    }

    private async Task<int> ApplyMappingsAsync(HostsEntry[] proposed, bool allowPrompt, CancellationToken cancellation)
    {
        if (proposed.Length == 0) return 0;
        var existing = (await engine.ListHostsAsync(cancellation)).ToDictionary(row => row.Hostname, row => row.Address);
        var changes = proposed.Where(row => !existing.TryGetValue(row.Hostname, out var current) || current != row.Address).ToArray();
        if (changes.Length == 0) return 0;
        cancellation.ThrowIfCancellationRequested();
        await engine.ChangeHostsAsync(Engine.ApplyArguments(changes), allowPrompt);
        return changes.Length;
    }

    private async Task LoadHostsAsync()
    {
        if (hostsReadActive) return;
        hostsReadActive = true;
        HostsStatus.Text = "Reading the system hosts file";
        UpdateActions();
        try
        {
            mappings = await engine.ListHostsAsync();
            HostsGrid.ItemsSource = mappings;
            HostsStatus.Text = administrator ? "Administrator access active" : "Changes require administrator approval";
            HostsEmpty.Text = "No Envo mappings";
        }
        catch (Exception error)
        {
            mappings = [];
            HostsGrid.ItemsSource = mappings;
            HostsStatus.Text = error.Message;
            HostsEmpty.Text = "Could not read managed mappings";
        }
        finally
        {
            hostsReadActive = false;
            HostsGrid.Visibility = Visible(mappings.Length > 0);
            HostsEmpty.Visibility = Visible(mappings.Length == 0);
            UpdateActions();
        }
    }

    private async void RefreshHosts(object sender, RoutedEventArgs args) => await LoadHostsAsync();

    private async void ApplyRoutes(object sender, RoutedEventArgs args)
    {
        var target = page == "Cloudflare" ? ScanTarget.Cloudflare : ScanTarget.GitHub;
        var proposed = ProposedMappings(target);
        if (proposed.Length == 0) return;
        string summary = proposed.Length == 1 ? proposed[0].Hostname : $"{proposed.Length} verified GitHub services";
        if (MessageBox.Show(this, $"Apply the latest verified addresses for {summary}?",
            "Update hosts", MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes) return;

        await EditHostsAsync(async () =>
        {
            int changed = await ApplyMappingsAsync(proposed, allowPrompt: true, CancellationToken.None);
            return changed == 0 ? "Hosts is already up to date" : $"{changed} hosts mappings updated";
        });
    }

    private async void ClearSelected(object sender, RoutedEventArgs args)
    {
        var selected = HostsGrid.SelectedItems.Cast<HostsEntry>().Select(row => row.Hostname).ToArray();
        if (selected.Length > 0) await ClearMappingsAsync(selected);
    }

    private async void ClearAll(object sender, RoutedEventArgs args)
    {
        if (mappings.Length > 0 && MessageBox.Show(this, "Remove every Envo-managed entry from hosts?",
            "Remove managed mappings", MessageBoxButton.YesNo, MessageBoxImage.Question) == MessageBoxResult.Yes)
            await ClearMappingsAsync([]);
    }

    private Task ClearMappingsAsync(string[] names) => EditHostsAsync(async () =>
    {
        await engine.ChangeHostsAsync(Engine.ClearArguments(names), allowPrompt: true);
        return names.Length == 0 ? "Envo mappings removed" : $"{names.Length} hosts mappings removed";
    });

    private async Task EditHostsAsync(Func<Task<string>> edit)
    {
        if (Busy || quitting) return;
        hostsChange = CompleteEditAsync();
        UpdateActions();
        try { await hostsChange; }
        finally
        {
            hostsChange = null;
            UpdateActions();
            ArmSchedule();
        }

        async Task CompleteEditAsync()
        {
            try
            {
                Notice("Updating hosts");
                var message = await edit();
                if (page == "Hosts") await LoadHostsAsync();
                Notice(message);
            }
            catch (Win32Exception error) when (error.NativeErrorCode == 1223) { Notice("Administrator approval canceled"); }
            catch (Exception error) { Notice(error.Message, error: true); }
        }
    }
}
