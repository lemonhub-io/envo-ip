mod catalog;
mod probe;

use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{self, Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand, ValueEnum, value_parser};
use futures_util::{StreamExt, stream};
use ipnet::IpNet;
use rand::{SeedableRng, rngs::SmallRng, seq::SliceRandom};
use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::{
    cli::{Family, interval},
    hosts::{HostsFile, hostname},
    report::save_snapshot,
    sample,
    selection::median,
};
use catalog::{Meta, ProbeKind, Service, Source, Target};
use probe::{Prober, Sample};

#[derive(Subcommand)]
pub enum Command {
    /// Measure GitHub services once and print a per-host ranking
    Scan {
        #[command(flatten)]
        options: Options,
        /// Also write the ranking to this file
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Refresh GitHub service rankings on a schedule
    Watch {
        #[command(flatten)]
        options: Options,
        /// Time between scans
        #[arg(long, default_value = "30m", value_parser = interval)]
        interval: Duration,
        /// File to update after each scan
        #[arg(long, default_value = "envo-github.json")]
        output: PathBuf,
    },
    /// Remove Envo IP hosts mappings for GitHub domains
    ClearHosts {
        /// Remove a specific hostname or omit to clear built-in GitHub hostnames
        #[arg(long = "domain", value_parser = hostname)]
        domains: Vec<String>,
        /// Hosts file to edit instead of the system file
        #[arg(long)]
        hosts_file: Option<PathBuf>,
    },
}

#[derive(Args)]
pub struct Options {
    /// Include a GitHub service group
    #[arg(long = "service", value_enum)]
    services: Vec<Service>,
    /// Include every built-in service, plus specified hostnames
    #[arg(long, conflicts_with = "services")]
    all_services: bool,
    /// Include a concrete GitHub hostname such as owner.github.io
    #[arg(long = "domain", value_parser = hostname)]
    domains: Vec<String>,
    /// Omit both Gist hostnames from the scan
    #[arg(long)]
    exclude_gist: bool,
    /// Add an IP candidate as HOSTNAME=IP
    #[arg(long = "seed", value_parser = parse_seed)]
    seeds: Vec<(String, IpAddr)>,
    /// Address families to measure
    #[arg(long, value_enum, default_value = "ipv4")]
    family: Family,
    /// Disable Cloudflare DNS over HTTPS recovery when initial candidates fail
    #[arg(long)]
    no_doh: bool,
    /// Maximum candidate IPs per domain
    #[arg(long, default_value_t = 24, value_parser = value_parser!(u16).range(2..=256))]
    candidates: u16,
    /// Maximum simultaneous network probes across domains
    #[arg(long, default_value_t = 32, value_parser = value_parser!(u16).range(1..=128))]
    concurrency: u16,
    /// Deadline per HTTPS or SSH probe in milliseconds
    #[arg(long, default_value_t = 4000, value_parser = value_parser!(u64).range(250..=60000))]
    timeout_ms: u64,
    /// Number of alternating reference and challenger measurements
    #[arg(long, default_value_t = 3, value_parser = value_parser!(u8).range(1..=9))]
    rounds: u8,
    /// Minimum median reduction in request time to replace a working reference
    #[arg(long, default_value_t = 10, value_parser = value_parser!(u8).range(0..=99))]
    min_gain_percent: u8,
    /// Apply independently verified GitHub mappings to hosts
    #[arg(long)]
    apply_hosts: bool,
    /// Hosts file to edit instead of the system file
    #[arg(long, requires = "apply_hosts")]
    hosts_file: Option<PathBuf>,
}

pub async fn run(command: Command) -> Result<()> {
    match command {
        Command::Scan { options, output } => {
            let hosts = prepare_hosts(&options, output.as_deref())?;
            let report = scan(&options, &previous(output.as_deref())).await?;
            publish(&report, output.as_deref(), hosts.as_ref())?;
            report.write(io::stdout().lock())
        }
        Command::Watch {
            options,
            interval,
            output,
        } => {
            let hosts = prepare_hosts(&options, Some(&output))?;
            tokio::select! {
                result = crate::shutdown() => result?,
                () = watch(&options, &output, hosts.as_ref(), interval) => (),
            }
            Ok(())
        }
        Command::ClearHosts {
            mut domains,
            hosts_file,
        } => {
            if domains.is_empty() {
                domains = catalog::targets(&[], &[], &Meta::default())?
                    .into_iter()
                    .map(|target| target.domain)
                    .collect();
            }
            HostsFile::new(hosts_file)?.clear(&domains)
        }
    }
}

fn prepare_hosts(options: &Options, output: Option<&Path>) -> Result<Option<HostsFile>> {
    if !options.apply_hosts {
        return Ok(None);
    }
    let hosts = HostsFile::new(options.hosts_file.clone())?;
    hosts.check_output(output)?;
    Ok(Some(hosts))
}

fn publish(report: &Report, output: Option<&Path>, hosts: Option<&HostsFile>) -> Result<()> {
    if let Some(path) = output {
        save_snapshot(path, |file| report.write(file))?;
    }
    if let Some(hosts) = hosts {
        hosts.apply_mappings(
            &report
                .routes
                .iter()
                .filter_map(|route| {
                    route
                        .selected_ip
                        .filter(|_| route.hosts_eligible)
                        .map(|ip| (route.domain.clone(), ip))
                })
                .collect(),
        )?;
    }
    Ok(())
}

async fn watch(options: &Options, output: &Path, hosts: Option<&HostsFile>, interval: Duration) {
    let mut earlier = previous(Some(output));
    loop {
        match scan(options, &earlier).await {
            Ok(report) => match publish(&report, Some(output), hosts) {
                Ok(()) => {
                    earlier.extend(report.routes.iter().filter_map(|route| {
                        route.selected_ip.map(|ip| (route.domain.clone(), ip))
                    }));
                    eprintln!(
                        "{}  {}/{} GitHub routes  {}",
                        report.measured_at_unix,
                        report
                            .routes
                            .iter()
                            .filter(|route| route.selected_ip.is_some())
                            .count(),
                        report.routes.len(),
                        output.display()
                    );
                }
                Err(error) => eprintln!("envo: {error:#}"),
            },
            Err(error) => eprintln!("envo: {error:#}"),
        }
        tokio::time::sleep(interval).await;
    }
}

#[derive(Serialize)]
struct Report {
    schema_version: u8,
    measured_at_unix: u64,
    elapsed_ms: f64,
    meta_error: Option<String>,
    routes: Vec<Route>,
}

impl Report {
    fn write(&self, mut writer: impl Write) -> Result<()> {
        serde_json::to_writer_pretty(&mut writer, self)?;
        writeln!(writer)?;
        writer.flush()?;
        Ok(())
    }
}

#[derive(Deserialize)]
struct Previous {
    routes: Vec<PreviousRoute>,
}
#[derive(Deserialize)]
struct PreviousRoute {
    domain: String,
    selected_ip: Option<IpAddr>,
}

fn previous(path: Option<&Path>) -> BTreeMap<String, IpAddr> {
    path.and_then(|path| File::open(path).ok())
        .and_then(|file| serde_json::from_reader::<_, Previous>(file.take(2 * 1024 * 1024)).ok())
        .map(|report| {
            report
                .routes
                .into_iter()
                .filter_map(|route| Some((route.domain, route.selected_ip?)))
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Serialize)]
struct Route {
    domain: String,
    service: Service,
    metric: &'static str,
    candidates: usize,
    verified: usize,
    dns_ips: Vec<IpAddr>,
    doh_ips: Vec<IpAddr>,
    reference_ip: Option<IpAddr>,
    selected_ip: Option<IpAddr>,
    selected_ms: Option<f64>,
    selected_mbps: Option<f64>,
    hosts_eligible: bool,
    decision: &'static str,
    paired_gain_percent: Option<f64>,
    reference: Vec<Option<Sample>>,
    challenger: Vec<Option<Sample>>,
    challenger_ip: Option<IpAddr>,
    first_error: Option<String>,
}

struct Work {
    target: Target,
    dns: Vec<IpAddr>,
    prior: Option<IpAddr>,
    candidates: Vec<IpAddr>,
}

async fn scan(options: &Options, prior: &BTreeMap<String, IpAddr>) -> Result<Report> {
    let started = Instant::now();
    crate::progress("discovery", "");
    let (meta, meta_error) = match probe::fetch_meta(prior.get("api.github.com").copied()).await {
        Ok(meta) => (meta, None),
        Err(error) => (Meta::default(), Some(format!("{error:#}"))),
    };
    let services = if options.all_services {
        Service::value_variants()
    } else {
        &options.services
    };
    let mut targets = catalog::targets(services, &options.domains, &meta)?;
    if options.exclude_gist {
        targets.retain(|target| {
            !matches!(
                target.domain.as_str(),
                "gist.github.com" | "gist.githubusercontent.com"
            )
        });
        ensure!(
            !targets.is_empty(),
            "no GitHub hostnames remain after excluding Gist"
        );
    }
    ensure!(
        options
            .seeds
            .iter()
            .all(|(domain, _)| targets.iter().any(|target| target.domain == *domain)),
        "every seed must name a selected GitHub domain"
    );
    let resolve = stream::iter(targets.iter())
        .map(|target| async {
            let ips = probe::resolve(&target.domain).await;
            (target.domain.as_str(), ips)
        })
        .buffer_unordered(16)
        .collect::<Vec<_>>();
    let release = async {
        if targets
            .iter()
            .any(|target| target.probe == ProbeKind::Release)
        {
            probe::release_probe_url(prior.get("github.com").copied())
                .await
                .map(Some)
        } else {
            Ok(None)
        }
    };
    let (answers, release) = tokio::join!(resolve, release);
    let answers: BTreeMap<_, _> = answers.into_iter().collect();
    let peers: Vec<_> = targets
        .iter()
        .filter(|target| matches!(target.source, Source::Content))
        .flat_map(|target| answers[target.domain.as_str()].iter().copied())
        .collect();
    let mut work = Vec::new();
    for target in &targets {
        let dns = unique(
            answers[target.domain.as_str()]
                .iter()
                .copied()
                .filter(|&ip| usable(ip, options.family)),
        );
        let prior = prior
            .get(&target.domain)
            .copied()
            .filter(|&ip| usable(ip, options.family));
        let candidates = candidates(target, &meta, &peers, &dns, prior, options);
        work.push(Work {
            target: target.clone(),
            dns,
            prior,
            candidates,
        });
    }
    let prober = Prober::new(
        Duration::from_millis(options.timeout_ms),
        usize::from(options.concurrency),
        &meta,
    )?;
    let target_count = work.len();
    let mut finished = 0;
    crate::progress("services", format_args!("0/{target_count}"));
    let mut routes = stream::iter(work)
        .map(|work| rank(work, &prober, options, &release))
        .buffer_unordered(4)
        .inspect(|_| {
            finished += 1;
            crate::progress("services", format_args!("{finished}/{target_count}"));
        })
        .collect::<Vec<_>>()
        .await;
    routes.sort_unstable_by(|left, right| left.domain.cmp(&right.domain));
    Ok(Report {
        schema_version: 1,
        measured_at_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        meta_error,
        routes,
    })
}

fn candidates(
    target: &Target,
    meta: &Meta,
    peers: &[IpAddr],
    dns: &[IpAddr],
    prior: Option<IpAddr>,
    options: &Options,
) -> Vec<IpAddr> {
    let limit = usize::from(options.candidates);
    let seeds = options
        .seeds
        .iter()
        .filter(|(domain, _)| target.domain == *domain)
        .map(|(_, ip)| *ip);
    let mut draw = unique(
        prior
            .into_iter()
            .chain(dns.iter().copied())
            .chain(seeds)
            .filter(|&ip| usable(ip, options.family)),
    );
    draw.truncate(limit);
    let mut exact = Vec::new();
    if matches!(target.source, Source::Content) {
        exact.extend(peers.iter().copied());
    }
    let mut ranges = Vec::new();
    for range in meta.ranges(target.source).iter().copied() {
        if !usable(range.network(), options.family) {
            continue;
        }
        let address_bits = if matches!(range, IpNet::V4(_)) {
            32
        } else {
            128
        };
        if range.prefix_len() == address_bits {
            exact.push(range.network());
        } else {
            ranges.push(range);
        }
    }
    let mut exact = unique(
        exact
            .into_iter()
            .filter(|ip| usable(*ip, options.family) && !draw.contains(ip)),
    );
    exact.shuffle(&mut SmallRng::from_rng(&mut rand::rng()));
    let reserve = if ranges.is_empty() { 0 } else { limit / 4 };
    let take = limit.saturating_sub(draw.len() + reserve);
    draw.extend(exact.iter().take(take).copied());
    let mut expanded = sample::candidates(&IpNet::aggregate(&ranges), limit, &draw, false, false);
    let mut seen: HashSet<_> = expanded.iter().copied().collect();
    expanded.extend(
        exact
            .into_iter()
            .filter(|ip| seen.insert(*ip))
            .take(limit - expanded.len()),
    );
    expanded
}

fn unique(ips: impl IntoIterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut seen = HashSet::new();
    ips.into_iter().filter(|&ip| seen.insert(ip)).collect()
}

fn usable(ip: IpAddr, family: Family) -> bool {
    match ip {
        IpAddr::V4(ip) if !matches!(family, Family::Ipv6) => {
            let [a, b, _, _] = ip.octets();
            (1..224).contains(&a)
                && a != 127
                && !(a == 100 && (64..=127).contains(&b))
                && !ip.is_private()
                && !ip.is_link_local()
                && !ip.is_documentation()
        }
        IpAddr::V6(ip) if !matches!(family, Family::Ipv4) => (ip.segments()[0] & 0xe000) == 0x2000,
        _ => false,
    }
}

fn parse_seed(raw: &str) -> Result<(String, IpAddr), String> {
    let (domain, ip) = raw.split_once('=').ok_or("expected HOSTNAME=IP")?;
    let ip = ip.parse().map_err(|_| "expected a valid IP address")?;
    if !usable(ip, Family::Dual) {
        return Err("expected a public IP address".to_owned());
    }
    Ok((hostname(domain)?, ip))
}

async fn rank(
    mut work: Work,
    prober: &Prober,
    options: &Options,
    release: &Result<Option<Url>>,
) -> Route {
    let kind = work.target.probe;
    let mut route = Route {
        domain: work.target.domain.clone(),
        service: work.target.service,
        metric: "response_headers",
        candidates: 0,
        verified: 0,
        dns_ips: work.dns,
        doh_ips: Vec::new(),
        reference_ip: None,
        selected_ip: None,
        selected_ms: None,
        selected_mbps: None,
        hosts_eligible: false,
        decision: "unavailable",
        paired_gain_percent: None,
        reference: Vec::new(),
        challenger: Vec::new(),
        challenger_ip: None,
        first_error: None,
    };
    let mut protect_unsigned_release = false;
    let url = match (kind, release) {
        (ProbeKind::Ssh, _) => {
            route.metric = "ssh_host_key_exchange";
            None
        }
        (ProbeKind::Release, Ok(Some(url))) => Some(url.clone()),
        (ProbeKind::Release, _) => {
            work.target.probe = ProbeKind::Reachability;
            protect_unsigned_release = true;
            route.first_error = release
                .as_ref()
                .err()
                .map(|error| format!("release sample unavailable: {error:#}"));
            Url::parse(&format!("https://{}/", route.domain)).ok()
        }
        _ => Url::parse(&format!("https://{}{}", route.domain, work.target.path)).ok(),
    };
    let body = matches!(work.target.probe, ProbeKind::Download | ProbeKind::Release);
    if body {
        route.metric = "download_128_kib";
    }
    let target = &work.target;
    let url = url.as_ref();
    let limit = usize::from(options.candidates);
    let reserve = if options.no_doh {
        0
    } else {
        (limit / 4).clamp(1, 4)
    };
    work.candidates.truncate(limit - reserve);
    route.candidates = work.candidates.len();
    let mut passed = screen(
        prober,
        target,
        url,
        &work.candidates,
        &mut route.first_error,
    )
    .await;
    if passed.is_empty() && !options.no_doh {
        let v4 = async {
            if matches!(options.family, Family::Ipv6) {
                Ok(Vec::new())
            } else {
                probe::resolve_https(&target.domain, 1).await
            }
        };
        let v6 = async {
            if matches!(options.family, Family::Ipv4) {
                Ok(Vec::new())
            } else {
                probe::resolve_https(&target.domain, 28).await
            }
        };
        let (v4, v6) = tokio::join!(v4, v6);
        route.doh_ips = unique(
            v4.unwrap_or_default()
                .into_iter()
                .chain(v6.unwrap_or_default())
                .filter(|ip| usable(*ip, options.family) && !work.candidates.contains(ip)),
        )
        .into_iter()
        .take(reserve)
        .collect();
        route.candidates += route.doh_ips.len();
        passed = screen(prober, target, url, &route.doh_ips, &mut route.first_error).await;
    }
    passed.sort_unstable_by(|a, b| {
        a.1.elapsed_ms
            .total_cmp(&b.1.elapsed_ms)
            .then_with(|| a.0.cmp(&b.0))
    });
    route.verified = passed.len();
    let reference = work
        .prior
        .and_then(|prior| passed.iter().find(|(ip, _)| *ip == prior).copied())
        .or_else(|| {
            passed
                .iter()
                .find(|(ip, _)| route.dns_ips.contains(ip))
                .copied()
        });
    route.reference_ip = reference.map(|(ip, _)| ip);

    // Use a few real body samples for download services so header latency alone does not pick the challenger.
    let alternatives = passed
        .into_iter()
        .filter(|(ip, sample)| {
            reference.is_none_or(|(reference, expected)| {
                *ip != reference && comparable(target.probe, sample.status, expected.status)
            })
        })
        .take(if body { 3 } else { 2 });
    let mut alternatives: Vec<_> = alternatives.collect();
    if body {
        let mut transfers = Vec::new();
        for (ip, _) in alternatives {
            match prober.measure(target, url, ip, true).await {
                Ok(sample) => transfers.push((ip, sample)),
                Err(error) => {
                    route
                        .first_error
                        .get_or_insert_with(|| format!("{ip}: {error:#}"));
                }
            }
        }
        transfers.sort_unstable_by(|a, b| a.1.elapsed_ms.total_cmp(&b.1.elapsed_ms));
        alternatives = transfers;
    }

    let required = usize::from(options.rounds / 2 + 1);
    match (reference, alternatives.first().copied()) {
        (Some((control, expected)), Some((candidate, _))) => {
            route.challenger_ip = Some(candidate);
            for round in 0..options.rounds {
                let (reference, challenger) = if round % 2 == 0 {
                    let first = repeat(prober, target, url, control, body, expected.status).await;
                    (
                        first,
                        repeat(prober, target, url, candidate, body, expected.status).await,
                    )
                } else {
                    let first = repeat(prober, target, url, candidate, body, expected.status).await;
                    (
                        repeat(prober, target, url, control, body, expected.status).await,
                        first,
                    )
                };
                route.reference.push(reference);
                route.challenger.push(challenger);
            }
            let reference_successes = route.reference.iter().flatten().count();
            let challenger_successes = route.challenger.iter().flatten().count();
            let mut gains: Vec<_> = route
                .reference
                .iter()
                .zip(&route.challenger)
                .filter_map(|(a, b)| {
                    let first = a.as_ref()?.elapsed_ms;
                    let second = b.as_ref()?.elapsed_ms;
                    (first > 0.0).then(|| (1.0 - second / first) * 100.0)
                })
                .collect();
            route.paired_gain_percent = median(&mut gains);
            let reliable = challenger_successes >= required;
            if reliable && reference_successes < required {
                route.selected_ip = Some(candidate);
                route.decision = "reference_unreliable";
            } else if reliable
                && challenger_successes >= reference_successes
                && gains.len() >= required
                && route
                    .paired_gain_percent
                    .is_some_and(|gain| gain >= f64::from(options.min_gain_percent))
            {
                route.selected_ip = Some(candidate);
                route.decision = "confirmed_gain";
            } else if reference_successes >= required {
                route.selected_ip = Some(control);
                route.decision = "retain_reference";
            }
        }
        (Some((ip, expected)), None) => {
            for _ in 0..options.rounds {
                route
                    .reference
                    .push(repeat(prober, target, url, ip, body, expected.status).await);
            }
            if route.reference.iter().flatten().count() >= required {
                route.selected_ip = Some(ip);
                route.decision = "reference_only";
            }
        }
        (None, Some(_)) => {
            for (ip, expected) in alternatives {
                let mut results = Vec::new();
                for _ in 0..options.rounds {
                    results.push(repeat(prober, target, url, ip, body, expected.status).await);
                }
                if results.iter().flatten().count() >= required {
                    route.selected_ip = Some(ip);
                    route.challenger_ip = Some(ip);
                    route.challenger = results;
                    route.decision = "verified_fallback";
                    break;
                }
            }
        }
        (None, None) => {}
    }
    if let Some(ip) = route.selected_ip {
        let changed = matches!(
            route.decision,
            "confirmed_gain" | "reference_unreliable" | "verified_fallback"
        ) || !route.dns_ips.contains(&ip);
        route.hosts_eligible = changed
            && !protect_unsigned_release
            && (target.probe != ProbeKind::Reachability || route.reference_ip.is_some());
        if target.domain == "github.com" {
            if let Err(error) = prober.verify_web(ip).await {
                route.hosts_eligible = false;
                route
                    .first_error
                    .get_or_insert_with(|| format!("web compatibility: {error:#}"));
            } else if let Some(control) = route.reference_ip.filter(|&control| control != ip)
                && prober.verify_git_ssh(control).await.is_ok()
                && prober.verify_git_ssh(ip).await.is_err()
            {
                route.hosts_eligible = false;
                route.decision = "ssh22_compatibility";
            }
        }
        let samples = if route.reference_ip == Some(ip) {
            &route.reference
        } else {
            &route.challenger
        };
        route.selected_ms = median(
            &mut samples
                .iter()
                .flatten()
                .map(|sample| sample.elapsed_ms)
                .collect::<Vec<_>>(),
        );
        if body {
            route.selected_mbps = route
                .selected_ms
                .filter(|&elapsed| elapsed > 0.0)
                .map(|elapsed| probe::DOWNLOAD_BYTES as f64 * 8.0 / elapsed / 1000.0);
        }
    }
    route
}

async fn screen(
    prober: &Prober,
    target: &Target,
    url: Option<&Url>,
    ips: &[IpAddr],
    first_error: &mut Option<String>,
) -> Vec<(IpAddr, Sample)> {
    let results = stream::iter(ips.iter().copied())
        .map(|ip| async move { (ip, prober.measure(target, url, ip, false).await) })
        .buffer_unordered(8)
        .collect::<Vec<_>>()
        .await;
    let mut passed = Vec::new();
    for (ip, result) in results {
        match result {
            Ok(sample) => passed.push((ip, sample)),
            Err(error) => {
                first_error.get_or_insert_with(|| format!("{ip}: {error:#}"));
            }
        }
    }
    passed
}

fn comparable(kind: ProbeKind, got: Option<u16>, expected: Option<u16>) -> bool {
    // A CDN error page is not an improvement over the same host returning content or its normal redirect.
    kind != ProbeKind::Reachability || got == expected
}

async fn repeat(
    prober: &Prober,
    target: &Target,
    url: Option<&Url>,
    ip: IpAddr,
    body: bool,
    expected: Option<u16>,
) -> Option<Sample> {
    prober
        .measure(target, url, ip, body)
        .await
        .ok()
        .filter(|sample| comparable(target.probe, sample.status, expected))
}
