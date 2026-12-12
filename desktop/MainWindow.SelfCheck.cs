using System.Net;
using System.Net.Sockets;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;

namespace Envo;

public partial class MainWindow
{
    internal async Task SelfCheckAsync()
    {
        Show();
        if (Title != "Envo IP" || tray.Text != Title)
            throw new InvalidOperationException("The window and tray should display Envo IP");
        VerifyChineseResources();
        if (Localization.Language != "zh-CN" || PageTitle.Text != "网络概览")
            throw new InvalidOperationException("The installed client did not inherit its Chinese installation language");

        Navigate("Settings");
        LanguageChoice.SelectedIndex = 2;
        bool savedEnglish = SaveSettings();
        await Dispatcher.InvokeAsync(() => { }, DispatcherPriority.DataBind);
        if (!savedEnglish || PageTitle.Text != "Settings" || AutomationProperties.GetName(NavSettings) != "Settings")
            throw new InvalidOperationException("The English language choice did not update the window");
        LanguageChoice.SelectedIndex = 1;
        MinimumGain.Text = "１０";
        bool savedChinese = SaveSettings();
        await Dispatcher.InvokeAsync(() => { }, DispatcherPriority.DataBind);
        if (!savedChinese || PageTitle.Text != "设置" || AutomationProperties.GetName(NavSettings) != "设置" ||
            store.Read<ScanSettings>("settings.json") is not { Language: "zh-CN", MinimumGain: 10 })
            throw new InvalidOperationException("The Chinese language choice did not update or persist");

        Navigate("Cloudflare");
        var addresses = await Dns.GetHostAddressesAsync("speed.cloudflare.com", AddressFamily.InterNetwork);
        var ranges = Path.Combine(store.DirectoryPath, "测速 网段.txt");
        await File.WriteAllLinesAsync(ranges, addresses.Select(ip => ip.ToString()));
        settings = settings with
        {
            CloudflareRanges = ranges,
            CloudflareSamples = Math.Min(2, addresses.Length),
            CloudflareDownloadMiB = 1,
            Depth = ScanDepth.Quick,
            ScheduleCloudflare = true
        };

        var triggered = new TaskCompletionSource();
        void CaptureTick(object? sender, EventArgs args) => triggered.TrySetResult();
        scheduler.Tick += CaptureTick;
        ArmSchedule();
        await triggered.Task.WaitAsync(TimeSpan.FromSeconds(8));
        scheduler.Tick -= CaptureTick;
        await (activeScan ?? throw new InvalidOperationException("The schedule did not start the engine"));
        settings = settings with { ScheduleCloudflare = false };
        scheduler.Stop();
        UpdateStatus();
        if (cloudflare is null || recent.FirstOrDefault() is not { Success: true } ||
            RoutesGrid.Items.Count == 0 || cloudflare.Selected.DownloadMbps <= 0 ||
            !File.Exists(store.ReportPath(ScanTarget.Cloudflare)))
        {
            throw new InvalidOperationException("No ranked route in the Windows client · " + StatusMessage.Text);
        }

        var original = "# Windows hosts fixture\r\n127.0.0.1 localhost\r\n";
        var alternate = Path.Combine(store.DirectoryPath, "hosts");
        await File.WriteAllTextAsync(alternate, original);
        var entries = ProposedMappings(ScanTarget.Cloudflare);
        await engine.RunAsync([.. Engine.ApplyArguments(entries), "--hosts-file", alternate], CancellationToken.None);
        var written = await engine.ListHostsAsync(path: alternate);
        if (!written.SequenceEqual(entries))
            throw new InvalidOperationException("The selected route did not round trip through the hosts file");
        await engine.RunAsync(["clear-hosts", "--hosts-file", alternate], CancellationToken.None);
        if (await File.ReadAllTextAsync(alternate) != original)
            throw new InvalidOperationException("Clearing mappings did not preserve the unmanaged hosts file");

        Navigate("Overview");
        await Dispatcher.InvokeAsync(() => { }, DispatcherPriority.ContextIdle);
        var bitmap = new RenderTargetBitmap((int)ActualWidth, (int)ActualHeight, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(this);
        var png = new PngBitmapEncoder();
        png.Frames.Add(BitmapFrame.Create(bitmap));
        using var image = File.Create(Path.Combine(store.DirectoryPath, "envo-windows.png"));
        png.Save(image);
        quitting = true;
        tray.ContextMenuStrip?.Dispose();
        tray.Dispose();
        trayIcon.Dispose();
    }
}
