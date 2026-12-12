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
    private const string Prefix = "envo-progress:";
    private const string EngineResource = "Envo.engine.exe";
    private string? executable;

    public async Task<string> RunAsync(
        IEnumerable<string> args, CancellationToken cancellation, IProgress<string>? progress = null)
    {
        var executable = ResolveExecutable();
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
        if (!process.Start()) throw new LocalizedError("CannotStartEngine");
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
            throw new EngineFailure(process.ExitCode, errors.Result.Trim());
        return output.Result;

        string ResolveExecutable()
        {
            if (this.executable is not null && File.Exists(this.executable)) return this.executable;
            byte[]? embedded = EmbeddedEngine();
            foreach (var root in InstallRoots())
            {
                var path = Path.Combine(root, "engine", "envo.exe");
                if (embedded is null)
                {
                    if (File.Exists(path)) return this.executable = path;
                    continue;
                }
                if (File.Exists(path) && new FileInfo(path).Length == embedded.Length)
                    return this.executable = path;
                if (TryWriteEngine(path, embedded)) return this.executable = path;
            }
            throw new LocalizedError("MissingEngine");
        }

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
            throw new LocalizedError("StartAdminForHosts");

        using var elevated = StartElevated(["--hosts-elevated", Localization.Language, .. args]);
        await elevated.WaitForExitAsync();
        if (elevated.ExitCode != 0)
            throw new LocalizedError("ElevatedHostsFailed");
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

    private static IEnumerable<string> InstallRoots()
    {
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var root in new[] { ProcessDirectory(), AppContext.BaseDirectory, DataDirectory() })
        {
            if (string.IsNullOrWhiteSpace(root)) continue;
            var full = Path.TrimEndingDirectorySeparator(Path.GetFullPath(root));
            if (seen.Add(full)) yield return full;
        }
    }

    private static string? ProcessDirectory() =>
        Path.GetDirectoryName(Environment.ProcessPath);

    private static string DataDirectory() =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Envo");

    private static byte[]? EmbeddedEngine()
    {
        using var resource = typeof(Engine).Assembly.GetManifestResourceStream(EngineResource);
        if (resource is null) return null;
        var bytes = new byte[resource.Length];
        resource.ReadExactly(bytes);
        return bytes;
    }

    private static bool TryWriteEngine(string path, byte[] bytes)
    {
        var directory = Path.GetDirectoryName(path);
        if (string.IsNullOrEmpty(directory)) return false;
        var temporary = path + ".new";
        try
        {
            Directory.CreateDirectory(directory);
            File.WriteAllBytes(temporary, bytes);
            File.Move(temporary, path, overwrite: true);
            return true;
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            try { if (File.Exists(temporary)) File.Delete(temporary); } catch (IOException) { }
            return false;
        }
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
        return Process.Start(launch) ?? throw new LocalizedError("CannotStartAdmin");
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
