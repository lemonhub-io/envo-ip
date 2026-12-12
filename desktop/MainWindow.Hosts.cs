using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;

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
        HostsStatus.Text = Text("ReadingHosts");
        UpdateActions();
        try
        {
            mappings = await engine.ListHostsAsync();
            HostsGrid.ItemsSource = mappings;
            HostsStatus.ToolTip = null;
            HostsStatus.Text = Text(administrator ? "AdminActive" : "HostsNeedsApproval");
            HostsEmpty.Text = Text("NoMappings");
        }
        catch (Exception error)
        {
            mappings = [];
            HostsGrid.ItemsSource = mappings;
            HostsStatus.Text = Explain(error, "CannotReadMappings");
            HostsStatus.ToolTip = error.Message;
            HostsEmpty.Text = Text("CannotReadMappings");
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
        string summary = proposed.Length == 1 ? proposed[0].Hostname : Text("GitHubVerifiedCount", proposed.Length);
        if (!ConfirmHosts(Text("UpdateHosts"), Text("ApplyAddressesPrompt", summary), Text("ApplyToHosts"))) return;

        await EditHostsAsync(async () =>
        {
            int changed = await ApplyMappingsAsync(proposed, allowPrompt: true, CancellationToken.None);
            return changed == 0 ? Text("HostsUpToDate") : Text("MappingsUpdated", changed);
        });
    }

    private async void ClearSelected(object sender, RoutedEventArgs args)
    {
        var selected = HostsGrid.SelectedItems.Cast<HostsEntry>().Select(row => row.Hostname).ToArray();
        if (selected.Length > 0) await ClearMappingsAsync(selected);
    }

    private async void ClearAll(object sender, RoutedEventArgs args)
    {
        if (mappings.Length > 0 && ConfirmHosts(Text("RemoveMappings"), Text("RemoveAllPrompt"), Text("RemoveAll")))
            await ClearMappingsAsync([]);
    }

    private bool ConfirmHosts(string title, string message, string action)
    {
        var dialog = new Window
        {
            Owner = this, Title = title, Language = Language, FontFamily = FontFamily, FontSize = FontSize,
            ShowInTaskbar = false, ResizeMode = ResizeMode.NoResize, Width = 420,
            SizeToContent = SizeToContent.Height, WindowStartupLocation = WindowStartupLocation.CenterOwner
        };
        dialog.SetResourceReference(BackgroundProperty, "Surface");
        dialog.SetResourceReference(ForegroundProperty, "Text");
        var cancel = new Button { Content = Text("Cancel"), IsCancel = true, Margin = new Thickness(0, 0, 8, 0) };
        var confirm = new Button { Content = action, Style = (Style)FindResource("Primary") };
        confirm.Click += (_, _) => dialog.DialogResult = true;
        var actions = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right };
        actions.Children.Add(cancel);
        actions.Children.Add(confirm);
        var content = new StackPanel { Margin = new Thickness(20) };
        content.Children.Add(new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 0, 0, 16) });
        content.Children.Add(actions);
        dialog.Content = content;
        dialog.Loaded += (_, _) => cancel.Focus();
        return dialog.ShowDialog() == true;
    }

    private Task ClearMappingsAsync(string[] names) => EditHostsAsync(async () =>
    {
        await engine.ChangeHostsAsync(Engine.ClearArguments(names), allowPrompt: true);
        return names.Length == 0 ? Text("MappingsCleared") : Text("MappingsRemoved", names.Length);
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
                Notice(Text("UpdatingHosts"));
                var message = await edit();
                if (page == "Hosts") await LoadHostsAsync();
                Notice(message);
            }
            catch (Win32Exception error) when (error.NativeErrorCode == 1223) { Notice(Text("AdminCanceled")); }
            catch (Exception error) { NoticeFailure(error, "HostsFailed"); }
        }
    }
}
