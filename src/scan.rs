use std::{
    cmp::Reverse,
    net::IpAddr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream};

use crate::{
    cli::{Family, ScanOptions},
    probe::{Eligible, Probe, Transfer},
    ranges::RangeSource,
    report::{RankedIp, Report},
    sample,
    selection::{Decision, Pair, ReferenceSource, Selection, median, shortlist},
};

pub struct Scanner {
    ranges: RangeSource,
    probe: Probe,
    family: Family,
    samples: usize,
    concurrency: usize,
    finalists: usize,
    attempts: u8,
    download_bytes: u64,
    download_window_ms: u64,
    baseline: Option<IpAddr>,
    use_system_resolver: bool,
    confirm_rounds: u8,
    min_gain_percent: u16,
}

impl Scanner {
    pub fn new(options: ScanOptions) -> Result<Self> {
        let probe = Probe::new(&options)?;
        let use_system_resolver = options.ranges.is_none() && options.baseline.is_none();
        Ok(Self {
            ranges: RangeSource::new(options.ranges)?,
            probe,
            family: options.family,
            samples: usize::from(options.samples),
            concurrency: usize::from(options.concurrency),
            finalists: usize::from(options.finalists),
            attempts: options.attempts,
            download_bytes: options.download_bytes,
            download_window_ms: options.download_window_ms,
            baseline: options.baseline,
            use_system_resolver,
            confirm_rounds: options.confirm_rounds,
            min_gain_percent: options.min_gain_percent,
        })
    }

    pub fn origin(&self) -> &str {
        &self.probe.origin
    }

    async fn screen(&self, previous: Option<IpAddr>) -> Result<Screened> {
        let fetch_system = async {
            if self.use_system_resolver && self.samples > 1 && self.finalists > 1 {
                self.probe.system_ips().await
            } else {
                Vec::new()
            }
        };
        let (ranges, system_ips) = tokio::join!(self.ranges.load(self.family), fetch_system);
        let ranges = ranges?;
        let includes = |ip: &IpAddr| ranges.iter().any(|range| range.contains(ip));
        let previous = previous.filter(|ip| self.samples > 1 && self.finalists > 1 && includes(ip));
        if let Some(ip) = self.baseline {
            ensure!(
                includes(&ip),
                "reference IP {ip} is outside the selected ranges"
            );
        }
        let system_ips: Vec<_> = system_ips.into_iter().filter(includes).collect();
        let mut seeds = Vec::new();
        for ip in self.baseline.into_iter().chain(previous) {
            if !seeds.contains(&ip) && seeds.len() < self.samples {
                seeds.push(ip);
            }
        }
        for &ip in &system_ips {
            if seeds.len() >= self.samples.saturating_sub(1) {
                break;
            }
            if !seeds.contains(&ip) {
                seeds.push(ip);
            }
        }
        let ips = sample::candidates(&ranges, self.samples, &seeds);
        let candidates = ips.len();
        let tcp: Vec<_> = stream::iter(ips)
            .map(|ip| self.probe.tcp(ip))
            .buffer_unordered(self.concurrency)
            .filter_map(std::future::ready)
            .collect()
            .await;
        let reachable = tcp.len();
        ensure!(
            reachable > 0,
            "no TCP candidate passed out of {candidates} sampled IPs"
        );

        let checks = stream::iter(tcp)
            .map(|route| self.probe.verify(route))
            .buffer_unordered(self.concurrency)
            .collect::<Vec<_>>()
            .await;
        let mut eligible = Vec::with_capacity(reachable);
        let mut first_error = None;
        for result in checks {
            match result {
                Ok(route) => eligible.push(route),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        if eligible.is_empty() {
            return Err(first_error.context("missing HTTPS verification result")?).context(
                format!("none of {reachable} TCP candidates verified the HTTPS target"),
            );
        }
        eligible.sort_unstable_by_key(|route| {
            (
                route.ttfb,
                Reverse(route.tcp.successes),
                route.tcp.median,
                route.tcp.ip,
            )
        });

        let reference = if let Some(ip) = self.baseline {
            eligible
                .iter()
                .position(|route| route.tcp.ip == ip)
                .map(|index| (index, ReferenceSource::Explicit))
        } else {
            previous
                .and_then(|ip| eligible.iter().position(|route| route.tcp.ip == ip))
                .map(|index| (index, ReferenceSource::Incumbent))
                .or_else(|| {
                    eligible
                        .iter()
                        .position(|route| system_ips.contains(&route.tcp.ip))
                        .map(|index| (index, ReferenceSource::SystemResolver))
                })
        };
        Ok(Screened {
            candidates,
            reachable,
            eligible,
            reference,
        })
    }

    pub async fn scan(&self, previous: Option<IpAddr>) -> Result<Report> {
        let Screened {
            candidates,
            reachable,
            eligible,
            reference,
        } = self.screen(previous).await?;
        let ordered = shortlist(&eligible, reference.map(|(index, _)| index), self.finalists);
        let mut trials: Vec<_> = ordered
            .into_iter()
            .map(|index| Trial::new(&eligible[index]))
            .collect();
        let mut first_error = None;
        for trial in &mut trials {
            if let Err(error) = trial.run(&self.probe).await {
                first_error.get_or_insert(error);
            }
        }

        let mut selection = Selection {
            reference_ip: reference.map(|(index, _)| eligible[index].tcp.ip),
            reference_source: reference.map(|(_, source)| source),
            challenger_ip: None,
            min_gain_percent: self.min_gain_percent,
            median_paired_gain_percent: None,
            decision: if reference.is_some() {
                Decision::ReferenceOnly
            } else {
                Decision::NoReference
            },
            pairs: Vec::new(),
        };
        let selected = if reference.is_some() {
            self.confirm(&mut trials, &mut selection).await?
        } else {
            None
        };

        let downloads_attempted = trials.len();
        let download_requests = trials
            .iter()
            .map(|trial| usize::from(trial.attempted))
            .sum();
        let mut results: Vec<_> = trials.into_iter().filter_map(Trial::finish).collect();
        results.sort_unstable_by(|left, right| {
            right
                .download_mbps
                .total_cmp(&left.download_mbps)
                .then_with(|| left.tcp_latency_ms.total_cmp(&right.tcp_latency_ms))
                .then_with(|| left.ip.cmp(&right.ip))
        });
        let Some(best) = results.first() else {
            return Err(first_error.context("no download completed")?)
                .context(format!("all {downloads_attempted} HTTPS downloads failed"));
        };
        Ok(Report {
            schema_version: 2,
            measured_at_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
            origin: self.origin().to_owned(),
            candidates,
            reachable,
            https_verified: eligible.len(),
            downloads_attempted,
            download_requests,
            tcp_attempts: self.attempts,
            download_bytes: self.download_bytes,
            download_window_ms: self.download_window_ms,
            best_ip: best.ip,
            selected_ip: selected.unwrap_or(best.ip),
            selection,
            results,
        })
    }

    async fn confirm(
        &self,
        trials: &mut [Trial<'_>],
        selection: &mut Selection,
    ) -> Result<Option<IpAddr>> {
        let (control, alternatives) = trials.split_at_mut(1);
        let control = &mut control[0];
        let challenger = alternatives
            .iter_mut()
            .filter(|trial| !trial.transfers.is_empty())
            .max_by(|left, right| {
                left.transfers[0]
                    .download_mbps()
                    .total_cmp(&right.transfers[0].download_mbps())
            });
        let Some(challenger) = challenger else {
            return Ok((!control.transfers.is_empty()).then(|| control.ip()));
        };

        selection.challenger_ip = Some(challenger.ip());
        for round in 0..self.confirm_rounds {
            let (reference_mbps, challenger_mbps) = if round % 2 == 0 {
                let reference = control.run(&self.probe).await.ok();
                (reference, challenger.run(&self.probe).await.ok())
            } else {
                let alternative = challenger.run(&self.probe).await.ok();
                (control.run(&self.probe).await.ok(), alternative)
            };
            selection.pairs.push(Pair {
                reference_mbps,
                challenger_mbps,
            });
        }
        let use_challenger = selection.confirm();
        ensure!(
            use_challenger || !control.transfers.is_empty(),
            "neither route passed confirmation"
        );
        Ok(Some(if use_challenger {
            challenger.ip()
        } else {
            control.ip()
        }))
    }
}

struct Screened {
    candidates: usize,
    reachable: usize,
    eligible: Vec<Eligible>,
    reference: Option<(usize, ReferenceSource)>,
}

struct Trial<'a> {
    route: &'a Eligible,
    attempted: u8,
    transfers: Vec<Transfer>,
}

impl<'a> Trial<'a> {
    fn new(route: &'a Eligible) -> Self {
        Self {
            route,
            attempted: 0,
            transfers: Vec::new(),
        }
    }

    fn ip(&self) -> IpAddr {
        self.route.tcp.ip
    }

    async fn run(&mut self, probe: &Probe) -> Result<f64> {
        self.attempted += 1;
        let ip = self.ip();
        let transfer = probe
            .download(ip)
            .await
            .with_context(|| format!("download via {ip}"))?;
        let speed = transfer.download_mbps();
        self.transfers.push(transfer);
        Ok(speed)
    }

    fn finish(self) -> Option<RankedIp> {
        let transfers = &self.transfers;
        let mut colos: Vec<_> = self
            .route
            .colo
            .iter()
            .chain(
                transfers
                    .iter()
                    .filter_map(|transfer| transfer.colo.as_ref()),
            )
            .cloned()
            .collect();
        colos.sort_unstable();
        colos.dedup();
        Some(RankedIp {
            ip: self.ip(),
            tcp_latency_ms: ms(self.route.tcp.median),
            tcp_successes: self.route.tcp.successes,
            https_latency_ms: ms(self.route.ttfb),
            colos,
            download_ms: median(
                &mut transfers
                    .iter()
                    .map(|transfer| ms(transfer.elapsed))
                    .collect::<Vec<_>>(),
            )?,
            download_mbps: median(
                &mut transfers
                    .iter()
                    .map(Transfer::download_mbps)
                    .collect::<Vec<_>>(),
            )?,
            ttfb_ms: median(
                &mut transfers
                    .iter()
                    .map(|transfer| ms(transfer.ttfb))
                    .collect::<Vec<_>>(),
            )?,
            body_mbps: median(
                &mut transfers
                    .iter()
                    .filter_map(Transfer::body_mbps)
                    .collect::<Vec<_>>(),
            ),
            median_download_bytes: median(
                &mut transfers
                    .iter()
                    .map(|transfer| transfer.bytes as f64)
                    .collect::<Vec<_>>(),
            )? as u64,
            download_attempts: self.attempted,
            download_successes: transfers.len() as u8,
            window_limited: transfers
                .iter()
                .filter(|transfer| transfer.duration_limited)
                .count() as u8,
        })
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
