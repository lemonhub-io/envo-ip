using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using Microsoft.Win32;

namespace Envo;

public partial class MainWindow
{
    private void ApplyWindowLanguage()
    {
        Language = System.Windows.Markup.XmlLanguage.GetLanguage(Localization.Language);
        foreach (System.Windows.Forms.ToolStripItem item in tray.ContextMenuStrip!.Items)
            if (item.Name.Length != 0) item.Text = Text(item.Name);
        RenderPageHeader();
        Render();
        UpdateStatus();
    }

    private void PopulateSettings()
    {
        ScheduleCloudflare.IsChecked = settings.ScheduleCloudflare;
        ScheduleGitHub.IsChecked = settings.ScheduleGitHub;
        ScheduleInterval.Text = settings.IntervalMinutes.ToString(CultureInfo.InvariantCulture);
        KeepInTray.IsChecked = settings.KeepInTray;
        StartWithWindows.IsChecked = settings.StartWithWindows;
        AutoApply.IsChecked = settings.AutoApply;
        RenderAdminHelp();
        CloudflareUrl.Text = settings.CloudflareUrl;
        CloudflareRanges.Text = settings.CloudflareRanges;
        CloudflareFamily.SelectedIndex = FamilyIndex(settings.CloudflareFamily);
        CloudflareDepth.SelectedIndex = (int)settings.Depth;
        CloudflareSamples.Text = Format(settings.CloudflareSamples);
        CloudflareConcurrency.Text = Format(settings.CloudflareConcurrency);
        CloudflarePayload.Text = Format(settings.CloudflareDownloadMiB);
        GitHubScopeChoice.SelectedIndex = (int)settings.Scope;
        GitHubFamily.SelectedIndex = FamilyIndex(settings.GitHubFamily);
        GitHubDomains.Text = settings.GitHubDomains;
        GitHubSeeds.Text = settings.GitHubSeeds;
        GitHubCandidates.Text = Format(settings.GitHubCandidates);
        ExcludeGist.IsChecked = settings.ExcludeGist;
        UseDoh.IsChecked = settings.UseDoh;
        ThemeChoice.SelectedIndex = settings.Theme switch { "Light" => 1, "Dark" => 2, _ => 0 };
        LanguageChoice.SelectedIndex = (settings.Language ?? InitialPreference) switch
        {
            "zh-CN" => 1, "en-US" => 2, _ => 0
        };
        MinimumGain.Text = settings.MinimumGain.ToString(CultureInfo.InvariantCulture);

        static int FamilyIndex(string family) => family switch { "ipv6" => 1, "dual" => 2, _ => 0 };
        static string Format(int? value) => value?.ToString(CultureInfo.InvariantCulture) ?? "";
    }

    private void RenderAdminHelp() =>
        AdminHelp.Text = Text(administrator ? "AdminAutoApplyHelp" : "AutoApplyNeedsAdmin");

    private bool SaveSettings()
    {
        try
        {
            var updated = new ScanSettings
            {
                ScheduleCloudflare = ScheduleCloudflare.IsChecked == true,
                ScheduleGitHub = ScheduleGitHub.IsChecked == true,
                IntervalMinutes = Integer(ScheduleInterval, "IntervalMinutes", 1, 10080)!.Value,
                KeepInTray = KeepInTray.IsChecked == true,
                StartWithWindows = StartWithWindows.IsChecked == true,
                AutoApply = AutoApply.IsChecked == true,
                CloudflareUrl = CloudflareUrl.Text.Trim(),
                CloudflareRanges = CloudflareRanges.Text.Trim(),
                CloudflareFamily = Choice(CloudflareFamily, "ipv4"),
                Depth = (ScanDepth)Math.Max(0, CloudflareDepth.SelectedIndex),
                CloudflareSamples = Integer(CloudflareSamples, "CloudflareSampleLimit", 1, 16384, optional: true),
                CloudflareConcurrency = Integer(CloudflareConcurrency, "CloudflareConcurrency", 1, 256, optional: true),
                CloudflareDownloadMiB = Integer(CloudflarePayload, "CloudflareDownloadMiB", 1, 64, optional: true),
                Scope = (GitHubScope)Math.Max(0, GitHubScopeChoice.SelectedIndex),
                GitHubFamily = Choice(GitHubFamily, "ipv4"),
                GitHubDomains = GitHubDomains.Text.Trim(),
                GitHubSeeds = GitHubSeeds.Text.Trim(),
                GitHubCandidates = Integer(GitHubCandidates, "GitHubCandidates", 2, 256, optional: true),
                ExcludeGist = ExcludeGist.IsChecked == true,
                UseDoh = UseDoh.IsChecked == true,
                Theme = Choice(ThemeChoice, "System"),
                Language = Choice(LanguageChoice, "System"),
                MinimumGain = Integer(MinimumGain, "MinimumGain", 0, 99)!.Value
            };
            foreach (var target in Enum.GetValues<ScanTarget>())
                updated.Arguments(target, store.ReportPath(target), updated.Depth);
            bool startupChanged = settings.StartWithWindows != updated.StartWithWindows;
            if (startupChanged) Engine.SetSignIn(updated.StartWithWindows);
            try { store.Write("settings.json", updated); }
            catch
            {
                if (startupChanged) Engine.SetSignIn(settings.StartWithWindows);
                throw;
            }
            settings = updated;
            if (Select(settings.Language))
            {
                ApplyWindowLanguage();
                RenderAdminHelp();
            }
            Palette.Apply(settings.Theme);
            tray.Visible = settings.KeepInTray || AnyScheduled || settings.StartWithWindows;
            UpdateStatus();
            ArmSchedule();
            Notice(Text("SettingsSaved"));
            return true;
        }
        catch (Exception error)
        {
            NoticeFailure(error, "SettingsFailed");
            return false;
        }

        static int? Integer(TextBox box, string label, int min, int max, bool optional = false)
        {
            string value = box.Text.Trim().Normalize(System.Text.NormalizationForm.FormKC);
            if (optional && value.Length == 0) return null;
            if (!int.TryParse(value, NumberStyles.None, CultureInfo.InvariantCulture, out int number) || number < min || number > max)
                throw new LocalizedError("NumberRange", Text(label), min, max);
            return number;
        }

        static string Choice(ComboBox box, string fallback) =>
            box.SelectedItem is ComboBoxItem { Tag: string tag } ? tag : fallback;
    }

    private void BrowseRanges(object sender, RoutedEventArgs args)
    {
        var dialog = new OpenFileDialog { Title = Text("CustomRanges"), Filter = Text("TextFiles") };
        if (dialog.ShowDialog(this) == true) CloudflareRanges.Text = dialog.FileName;
    }

    private void OpenDataFolder(object sender, RoutedEventArgs args)
    {
        try
        {
            using var process = Process.Start(new ProcessStartInfo(store.DirectoryPath) { UseShellExecute = true });
        }
        catch (Exception error) { NoticeFailure(error, "OpenFolderFailed"); }
    }

    private async void RestartElevated(object sender, RoutedEventArgs args)
    {
        if (Busy || !SaveSettings()) return;
        try
        {
            using var elevated = Engine.StartElevated(["--elevated"]);
        }
        catch (Win32Exception error) when (error.NativeErrorCode == 1223)
        {
            Notice(Text("AdminCanceled"));
            return;
        }
        catch (Exception error)
        {
            NoticeFailure(error, "CannotStartAdmin");
            return;
        }
        await ExitAsync();
    }
}
