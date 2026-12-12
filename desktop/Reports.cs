using System.Text.Json;
using System.Text.Json.Serialization;

namespace Envo;

internal sealed record CloudflareResult(
    long MeasuredAtUnix, string Origin, int Candidates, int HttpsVerified, double ElapsedMs,
    string BestIp, string SelectedIp, Screening Screening, Selection Selection, CloudflareRoute[] Results)
{
    public Place? Locale { get; init; }
    public CloudflareRoute Selected => Results.First(route => route.Ip == SelectedIp);
}
internal sealed record Place(string Country, string? Colo, string? Optimization);
internal sealed record Screening(string Mode, int Prioritized, int Explored, int Skipped);
internal sealed record Selection(string? ReferenceIp, double? MedianPairedGainPercent, string Decision);
internal sealed record CloudflareRoute(
    string Ip, double TcpLatencyMs, double HttpsLatencyMs, string[] Colos, double DownloadMbps,
    double TtfbMs, double? BodyMbps, int DownloadSuccesses, int DownloadAttempts);
internal sealed record GitHubResult(long MeasuredAtUnix, double ElapsedMs, string? MetaError, GitHubRoute[] Routes);
internal sealed record GitHubRoute(
    string Domain, string Service, string? SelectedIp, double? SelectedMs, double? SelectedMbps,
    int Candidates, int Verified, string? ReferenceIp, bool HostsEligible, string Decision,
    double? PairedGainPercent, string? FirstError);

internal sealed record RunRecord(
    ScanTarget Target, DateTimeOffset Finished, bool Success, double? Metric, int Verified,
    int Candidates, double ElapsedMs, string Detail, string? Address = null, bool Canceled = false)
{
    private bool WasCanceled => Canceled || Detail == "Scan canceled";
    private bool HasGitHubResults => Target == ScanTarget.GitHub && Candidates > 0;
    [JsonIgnore] public string Service => Target.ToString();
    [JsonIgnore] public string When => Finished.ToLocalTime().ToString(Text("HistoryTimestamp"), Culture);
    [JsonIgnore] public string Outcome => Text(WasCanceled ? "Canceled" : Success ? "Completed" : "Failed");
    [JsonIgnore] public string Duration => ElapsedMs > 0 ? Text("Seconds", ElapsedMs / 1000) : "—";
    [JsonIgnore] public string? Diagnostic => !Success && !WasCanceled && !HasGitHubResults ? Detail : null;

    [JsonIgnore]
    public string Summary
    {
        get
        {
            if (WasCanceled) return Text("ScanCanceled");
            if (HasGitHubResults) return Text("GitHubVerified", Verified, Candidates);
            if (!Success) return ExplainEngine(Detail, "ScanFailed");
            if (Metric is not double rate) return Text("Completed");
            // Older activity files recorded the selected address in an English summary.
            var address = Address ?? Detail.Split(" via ", 2).ElementAtOrDefault(1);
            return address is not null ? Text("DownloadVia", rate, address) : Text("DownloadRate", rate);
        }
    }
}

internal sealed record HostsEntry(string Hostname, string Address);

internal sealed record RouteRow(
    string Name, string Address, double? Throughput, double? Latency, string Location,
    string State, string Detail, string? Reference = null, double? Gain = null, bool Eligible = false,
    string? Diagnostic = null)
{
    public string SpeedText => Throughput is double rate ? Text("DownloadRate", rate) : "—";
    public string LatencyText => Latency is double ms ? Text("LatencyValue", ms) : "—";
    public string DetailText => string.Join("  ·  ", new[]
    {
        Reference is { Length: > 0 } ? Text("Reference", Reference) : null,
        Gain is double gain ? Text("PairedGain", gain) : null,
        Detail,
        Diagnostic is { Length: > 0 } ? ExplainEngine(Diagnostic, "RouteVerificationFailed") : null
    }.Where(text => !string.IsNullOrWhiteSpace(text)));
}

internal sealed class LocalStore
{
    public static readonly JsonSerializerOptions Json = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        WriteIndented = true
    };
    public string DirectoryPath { get; }

    public LocalStore(string? directory = null)
    {
        DirectoryPath = directory ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Envo");
        Directory.CreateDirectory(DirectoryPath);
    }

    public string ReportPath(ScanTarget target) => Path.Combine(
        DirectoryPath, target == ScanTarget.Cloudflare ? "cloudflare.json" : "github.json");

    public T? Read<T>(string file) where T : class
    {
        var path = Path.Combine(DirectoryPath, file);
        if (!File.Exists(path)) return null;
        return Parse<T>(File.ReadAllText(path));
    }

    public void Write<T>(string file, T data)
    {
        var destination = Path.Combine(DirectoryPath, file);
        var temporary = destination + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            File.WriteAllText(temporary, JsonSerializer.Serialize(data, Json));
            File.Move(temporary, destination, overwrite: true);
        }
        finally
        {
            if (File.Exists(temporary)) File.Delete(temporary);
        }
    }

    public static T Parse<T>(string json) =>
        JsonSerializer.Deserialize<T>(json, Json) ?? throw new LocalizedError("InvalidReport");

    public static DateTimeOffset Timestamp(long unix) => DateTimeOffset.FromUnixTimeSeconds(unix);
}
