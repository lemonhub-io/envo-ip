using System.ComponentModel;
using System.Diagnostics;
using System.Net;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Text;
using Microsoft.Win32;

namespace Envo;

internal sealed class Engine
{
    private readonly string executable = Path.Combine(AppContext.BaseDirectory, "engine", "envo.exe");
    private const string Prefix = "envo-progress:";

    public async Task<string> RunAsync(
        IEnumerable<string> args, CancellationToken cancellation, IProgress<string>? progress = null)
    {
        if (!File.Exists(executable))
            throw new FileNotFoundException("The Envo engine is missing. Reinstall Envo or extract the entire ZIP");
        using var process = new Process
        {
            StartInfo = new ProcessStartInfo(executable)
            {
                UseShellExecute = false,
                WorkingDirectory = AppContext.BaseDirectory,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                StandardOutputEncoding = Encoding.UTF8,
                StandardErrorEncoding = Encoding.UTF8
            }
        };
        foreach (var arg in args)
            process.StartInfo.ArgumentList.Add(arg);
        if (progress is not null)
            process.StartInfo.Environment["ENVO_DESKTOP_PROGRESS"] = "1";

        cancellation.ThrowIfCancellationRequested();
        if (!process.Start()) throw new IOException("Could not start the Envo engine");
        using var stop = cancellation.Register(() =>
        {
            try { if (!process.HasExited) process.Kill(entireProcessTree: true); }
            catch (InvalidOperationException) { }
            catch (Win32Exception) { }
        });
        var output = process.StandardOutput.ReadToEndAsync();
        var errors = ReadErrorsAsync();
        await process.WaitForExitAsync().ConfigureAwait(false);
        await Task.WhenAll(output, errors).ConfigureAwait(false);
        cancellation.ThrowIfCancellationRequested();
        if (process.ExitCode != 0)
            throw new IOException(errors.Result.Trim() is { Length: > 0 } error ? error : $"Envo exited with code {process.ExitCode}");
        return output.Result;

        async Task<string> ReadErrorsAsync()
        {
            var log = new StringBuilder();
            while (await process.StandardError.ReadLineAsync().ConfigureAwait(false) is { } line)
            {
                if (line.StartsWith(Prefix, StringComparison.Ordinal))
                    progress?.Report(line[Prefix.Length..]);
                else
                    log.AppendLine(line);
            }
            return log.ToString();
        }
    }

    public async Task<HostsEntry[]> ListHostsAsync(CancellationToken cancellation = default, string? path = null)
    {
        string[] args = path is null ? ["hosts", "list"] : ["hosts", "list", "--hosts-file", path];
        var json = await RunAsync(args, cancellation);
        return LocalStore.Parse<Dictionary<string, string>>(json)
            .Select(entry => new HostsEntry(entry.Key, entry.Value)).ToArray();
    }

    public static string[] ApplyArguments(IEnumerable<HostsEntry> mappings) =>
        ["hosts", "apply", .. mappings.SelectMany(row => new[] { "--entry", $"{row.Hostname}={row.Address}" })];

    public static string[] ClearArguments(IEnumerable<string> names) =>
        ["clear-hosts", .. names.SelectMany(name => new[] { "--host", name })];

    public async Task ChangeHostsAsync(string[] args, bool allowPrompt)
    {
        if (IsAdministrator)
        {
            await RunAsync(args, CancellationToken.None);
            DnsFlushResolverCache();
            return;
        }
        if (!allowPrompt)
            throw new InvalidOperationException("Start Envo as administrator for scheduled hosts updates");

        using var elevated = StartElevated(["--hosts-elevated", .. args]);
        await elevated.WaitForExitAsync();
        if (elevated.ExitCode != 0)
            throw new IOException("The administrator process could not update hosts");
    }

    public static bool ValidElevatedArguments(string[] args)
    {
        if (args is ["hosts", "apply", .. var entries] && entries.Length > 0 && entries.Length % 2 == 0)
            return entries.Chunk(2).All(pair => pair[0] == "--entry" &&
                pair[1].Split('=', 2) is [var host, var address] &&
                host == ScanSettings.Hostname(host) && IPAddress.TryParse(address, out _));
        return args is ["clear-hosts", .. var names] && names.Length % 2 == 0 &&
            names.Chunk(2).All(pair => pair[0] == "--host" && pair[1] == ScanSettings.Hostname(pair[1]));
    }

    public static bool IsAdministrator
    {
        get
        {
            using var identity = WindowsIdentity.GetCurrent();
            return new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
        }
    }

    public static Process StartElevated(string[] args)
    {
        var launch = new ProcessStartInfo(Environment.ProcessPath!)
        {
            UseShellExecute = true,
            Verb = "runas",
            WorkingDirectory = AppContext.BaseDirectory
        };
        foreach (var arg in args) launch.ArgumentList.Add(arg);
        return Process.Start(launch) ?? throw new IOException("Could not start Envo as administrator");
    }

    public static void SetSignIn(bool enabled)
    {
        using var key = Registry.CurrentUser.CreateSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run");
        if (enabled)
            key.SetValue("Envo", $"\"{Environment.ProcessPath}\" --tray");
        else
            key.DeleteValue("Envo", throwOnMissingValue: false);
    }

    [DllImport("dnsapi.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DnsFlushResolverCache();
}
