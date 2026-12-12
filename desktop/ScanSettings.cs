using System.Globalization;
using System.Net;

namespace Envo;

internal enum ScanTarget { Cloudflare, GitHub }
internal enum ScanDepth { Adaptive, Quick, Full }
internal enum GitHubScope { Core, All, Custom }

internal sealed record ScanSettings
{
    private static readonly string[] CoreDomains =
    [
        "github.com", "api.github.com", "raw.githubusercontent.com", "codeload.github.com", "ssh.github.com"
    ];

    public string CloudflareUrl { get; init; } = "";
    public string CloudflareRanges { get; init; } = "";
    public string CloudflareFamily { get; init; } = "ipv4";
    public int? CloudflareSamples { get; init; }
    public int? CloudflareConcurrency { get; init; }
    public int? CloudflareDownloadMiB { get; init; }
    public ScanDepth Depth { get; init; }
    public string GitHubFamily { get; init; } = "ipv4";
    public GitHubScope Scope { get; init; }
    public string GitHubDomains { get; init; } = "";
    public string GitHubSeeds { get; init; } = "";
    public int? GitHubCandidates { get; init; }
    public int MinimumGain { get; init; } = 10;
    public bool ExcludeGist { get; init; } = true;
    public bool UseDoh { get; init; } = true;
    public bool ScheduleCloudflare { get; init; }
    public bool ScheduleGitHub { get; init; }
    public int IntervalMinutes { get; init; } = 30;
    public bool KeepInTray { get; init; } = true;
    public bool StartWithWindows { get; init; }
    public bool AutoApply { get; init; }
    public string Theme { get; init; } = "System";

    public bool Scheduled(ScanTarget target) =>
        target == ScanTarget.Cloudflare ? ScheduleCloudflare : ScheduleGitHub;

    public string[] Arguments(ScanTarget target, string output, ScanDepth depth)
    {
        List<string> args = target == ScanTarget.Cloudflare ? ["scan"] : ["github", "scan"];
        Add("--output", output);
        Add("--min-gain-percent", MinimumGain);
        if (target == ScanTarget.Cloudflare)
        {
            Add("--family", Family(CloudflareFamily));
            if (CloudflareUrl.Length > 0)
            {
                if (!Uri.TryCreate(CloudflareUrl, UriKind.Absolute, out var url) ||
                    url.Scheme != "https" || url.HostNameType != UriHostNameType.Dns ||
                    url.UserInfo.Length != 0 || url.Fragment.Length != 0)
                {
                    throw new ArgumentException("Use an HTTPS download URL with a DNS hostname");
                }
                Add("--url", CloudflareUrl);
            }
            if (CloudflareRanges.Length > 0)
            {
                if (!File.Exists(CloudflareRanges))
                    throw new ArgumentException("The Cloudflare ranges file could not be opened");
                Add("--ranges", CloudflareRanges);
            }
            Add("--concurrency", CloudflareConcurrency);
            Add("--samples", depth == ScanDepth.Quick ? Math.Min(CloudflareSamples ?? 512, 512) : CloudflareSamples);
            int? payload = CloudflareDownloadMiB;
            if (depth == ScanDepth.Quick)
            {
                payload = Math.Min(payload ?? 1, 1);
                Add("--https-candidates", 24);
                Add("--finalists", 3);
                Add("--challengers", 1);
                Add("--confirm-rounds", 2);
            }
            if (payload is int mib)
                Add("--download-bytes", mib * 1024 * 1024);
            if (depth == ScanDepth.Full)
                args.Add("--full-scan");
        }
        else
        {
            Add("--family", Family(GitHubFamily));
            Add("--candidates", GitHubCandidates);
            if (ExcludeGist)
                args.Add("--exclude-gist");
            if (!UseDoh)
                args.Add("--no-doh");
            var domains = Tokens(GitHubDomains).Select(Hostname).Distinct().ToArray();
            if (Scope == GitHubScope.Custom && domains.Length == 0)
                throw new ArgumentException("Add at least one GitHub hostname for a custom scan");
            if (Scope == GitHubScope.Core)
                domains = CoreDomains.Concat(domains).Distinct().ToArray();
            if (Scope == GitHubScope.All)
                args.Add("--all-services");
            foreach (string domain in domains) Add("--domain", domain);
            foreach (string raw in Tokens(GitHubSeeds))
            {
                var fields = raw.Split('=', 2);
                if (fields.Length != 2 || !IPAddress.TryParse(fields[1], out var ip))
                    throw new ArgumentException("Enter GitHub seed addresses as hostname=IP");
                Add("--seed", $"{Hostname(fields[0])}={ip}");
            }
        }
        return [.. args];

        void Add(string flag, object? value)
        {
            if (value is null) return;
            args.Add(flag);
            args.Add(Convert.ToString(value, CultureInfo.InvariantCulture)!);
        }
    }

    public static string Hostname(string value)
    {
        value = value.TrimEnd('.');
        if (value.Length > 253 || IPAddress.TryParse(value, out _) ||
            value.Split('.').Any(label => label.Length is 0 or > 63 ||
                label.StartsWith('-') || label.EndsWith('-') ||
                label.Any(c => !char.IsAsciiLetterOrDigit(c) && c != '-')))
        {
            throw new ArgumentException($"Invalid DNS hostname {value}");
        }
        return value.ToLowerInvariant();
    }

    private static string[] Tokens(string value) =>
        value.Split([',', ' ', '\r', '\n', '\t'], StringSplitOptions.RemoveEmptyEntries);

    private static string Family(string value) =>
        value is "ipv4" or "ipv6" or "dual" ? value : "ipv4";
}
