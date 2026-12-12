using System.Security.Principal;
using System.Windows;

namespace Envo;

public partial class App : Application
{
    public const string DisplayName = "Envo IP";

    private Mutex? instance;
    private EventWaitHandle? activate;
    private RegisteredWaitHandle? activationListener;
    private bool ownsInstance;

    protected override async void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        try
        {
            if (e.Args is ["--self-check", var directory])
            {
                await RunSelfCheckAsync(directory);
                return;
            }
            if (e.Args is ["--hosts-elevated", var language, .. var arguments])
            {
                Select(language);
                if (!Engine.IsAdministrator || !Engine.ValidElevatedArguments(arguments))
                    throw new LocalizedError("InvalidAdminRequest");
                await new Engine().ChangeHostsAsync(arguments, allowPrompt: false);
                Shutdown();
                return;
            }
            Select(InitialPreference);
            if (!AcquireInstance(e.Args.Contains("--elevated")))
            {
                Shutdown();
                return;
            }
            var window = new MainWindow();
            MainWindow = window;
            activationListener = ThreadPool.RegisterWaitForSingleObject(activate!,
                (_, _) => Dispatcher.BeginInvoke(new Action(window.ActivateFromTray)), null, Timeout.Infinite, false);
            window.Start(e.Args.Contains("--tray"));
        }
        catch (Exception error)
        {
            string fallback = e.Args.FirstOrDefault() == "--hosts-elevated" ? "HostsFailed" : "StartupFailed";
            MessageBox.Show(Explain(error, fallback), DisplayName, MessageBoxButton.OK, MessageBoxImage.Error);
            Shutdown(1);
        }
    }

    private async Task RunSelfCheckAsync(string directory)
    {
        int exitCode = 0;
        try
        {
            var window = new MainWindow(directory);
            MainWindow = window;
            await window.SelfCheckAsync();
        }
        catch (Exception error)
        {
            File.WriteAllText(Path.Combine(directory, "error.txt"), error.ToString());
            exitCode = 1;
        }
        Shutdown(exitCode);
    }

    private bool AcquireInstance(bool replacing)
    {
        using var identity = WindowsIdentity.GetCurrent();
        string key = $@"Local\Envo-{identity.User}";
        try
        {
            instance = new Mutex(false, key);
            try { ownsInstance = instance.WaitOne(replacing ? TimeSpan.FromSeconds(12) : TimeSpan.Zero); }
            catch (AbandonedMutexException) { ownsInstance = true; }

            if (!ownsInstance)
            {
                using var signal = EventWaitHandle.OpenExisting(key + "-activate");
                signal.Set();
                return false;
            }
            activate = new EventWaitHandle(false, EventResetMode.AutoReset, key + "-activate");
            return true;
        }
        catch (UnauthorizedAccessException)
        {
            MessageBox.Show(Text("AlreadyElevated"),
                DisplayName, MessageBoxButton.OK, MessageBoxImage.Information);
            return false;
        }
        catch (WaitHandleCannotBeOpenedException)
        {
            // Another instance may still be initializing its window.
            return false;
        }
    }

    protected override void OnExit(ExitEventArgs e)
    {
        activationListener?.Unregister(null);
        activate?.Dispose();
        if (ownsInstance) instance?.ReleaseMutex();
        instance?.Dispose();
        base.OnExit(e);
    }
}
