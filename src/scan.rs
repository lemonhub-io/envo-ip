use std::{
    collections::HashSet,
    net::IpAddr,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream};

use crate::{
    cli::{Family, ScanOptions},
    history::History,
    probe::{Eligible, Probe, TcpSample, Transfer},
    ranges::RangeSource,
    region::{self, Focus, Place},
    report::{RankedIp, Report, Screening},
    sample,
    selection::{
        Comparison, Decision, Pair, ReferenceSource, Selection, median, shortlist,
        verification_order,
    },
};

const MAX_HTTPS_CONCURRENCY: usize = 24;

pub struct Scanner {
    ranges: RangeSource,
    probe: Probe,
    family: Family,
    samples: Option<usize>,
    warm_samples: usize,
    full_scan: bool,
    concurrency: usize,
    https_candidates: usize,
    finalists: usize,
    attempts: u8,
    download_bytes: u64,
    download_window_ms: u64,
    baseline: Option<IpAddr>,
    use_system_resolver: bool,
    challengers: usize,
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
            samples: options.samples.map(usize::from),
            warm_samples: usize::from(options.warm_samples),
            full_scan: options.full_scan,
            concurrency: usize::from(options.concurrency),
            https_candidates: usize::from(options.https_candidates),
            finalists: usize::from(options.finalists),
            attempts: options.attempts,
            download_bytes: options.download_bytes,
            download_window_ms: options.download_window_ms,
            baseline: options.baseline,
            use_system_resolver,
            challengers: usize::from(options.challengers),
            confirm_rounds: options.confirm_rounds,
            min_gain_percent: options.min_gain_percent,
        })
    }

    pub fn origin(&self) -> &str {
        &self.probe.origin
    }

    pub fn supports_history(&self) -> bool {
        matches!(self.family, Family::Ipv4) && matches!(&self.ranges, RangeSource::Cloudflare(_))
    }

    async fn screen(
        &self,
        previous: Option<IpAddr>,
        mut history: Option<&mut History>,
        now: u64,
    ) -> Result<Screened> {
        let fetch_system = async {
            if self.use_system_resolver && self.samples != Some(1) && self.finalists > 1 {
                self.probe.system_ips().await
            } else {
                Vec::new()
            }
        };
        let (ranges, system_ips, place) = tokio::join!(
            self.ranges.load(self.family),
            fetch_system,
            region::detect()
        );
        let ranges = ranges?;
        let focus = place.as_ref().map(Place::focus).unwrap_or(Focus::Any);
        let stratify_ipv4 = matches!(&self.ranges, RangeSource::Cloudflare(_))
            && ranges
                .iter()
                .any(|range| matches!(range, ipnet::IpNet::V4(_)));
        let mut samples = self
            .samples
            .unwrap_or_else(|| sample::default_count(&ranges, stratify_ipv4));
        let includes = |ip: &IpAddr| ranges.iter().any(|range| range.contains(ip));
        let previous = previous.filter(|ip| samples > 1 && self.finalists > 1 && includes(ip));
        if let Some(ip) = self.baseline {
            ensure!(
                includes(&ip),
                "reference IP {ip} is outside the selected ranges"
            );
        }
        let system_ips: Vec<_> = system_ips.into_iter().filter(includes).collect();
        let mut seeds = Vec::new();
        for ip in self.baseline.into_iter().chain(previous) {
            if !seeds.contains(&ip) && seeds.len() < samples {
                seeds.push(ip);
            }
        }
        for &ip in &system_ips {
            if seeds.len()
                >= samples
                    .saturating_sub(1)
                    .min(self.https_candidates.saturating_sub(1))
            {
                break;
            }
            if !seeds.contains(&ip) {
                seeds.push(ip);
            }
        }
        if self.samples.is_none() && stratify_ipv4 {
            let ipv4_seeds = seeds.iter().filter_map(|&ip| sample::ipv4_subnet(ip));
            samples += ipv4_seeds.clone().count() - ipv4_seeds.collect::<HashSet<_>>().len();
        }
        let warm = !self.full_scan
            && samples > seeds.len().max(self.warm_samples)
            && history
                .as_ref()
                .is_some_and(|history| history.has_recent_routes(now));
        let pool_limit = if warm {
            samples.max(sample::ipv4_subnet_count(&ranges) + seeds.len())
        } else {
            samples
        };
        let pool = sample::candidates(
            &ranges,
            pool_limit,
            &seeds,
            stratify_ipv4,
            stratify_ipv4 && self.samples.is_none(),
        );
        let available_subnets = if stratify_ipv4 {
            sample::ipv4_subnet_count(&ranges)
        } else {
            0
        };
        let cold = &pool[..pool.len().min(samples)];
        let (warm_ips, mut screening) = if warm && let Some(history) = history.as_ref() {
            let (ips, mut screening) =
                history.prioritize(&pool, seeds.len(), self.warm_samples, now, focus, includes);
            screening.skipped = cold.len().saturating_sub(ips.len());
            (Some(ips), screening)
        } else {
            (
                None,
                full_screening(
                    if self.full_scan {
                        "refresh"
                    } else {
                        "discovery"
                    },
                    available_subnets,
                    cold.len(),
                ),
            )
        };

        let ips = warm_ips.as_deref().unwrap_or(cold);
        let measurement = self
            .measure(
                ips,
                &seeds,
                screening.prioritized,
                history.as_deref_mut(),
                now,
                focus,
            )
            .await;
        let (ips, measurements) = match measurement {
            Err(error) if warm && ips.len() < cold.len() => {
                screening = full_screening("recovery", available_subnets, cold.len());
                let recovered = self.measure(cold, &seeds, 0, history, now, focus).await;
                (
                    cold,
                    recovered.with_context(|| format!("full screening after {error:#}"))?,
                )
            }
            result => (ips, result?),
        };
        let Measurements {
            reachable,
            tcp_scan_ms,
            https_attempted,
            eligible,
        } = measurements;
        let candidates = ips.len();
        let ipv4_subnets = ips
            .iter()
            .filter_map(|&ip| sample::ipv4_subnet(ip))
            .collect::<HashSet<_>>()
            .len();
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
            ipv4_subnets,
            screening,
            reachable,
            tcp_scan_ms,
            https_attempted,
            eligible,
            reference,
            place,
        })
    }

    async fn measure(
        &self,
        ips: &[IpAddr],
        seeds: &[IpAddr],
        prioritized: usize,
        mut history: Option<&mut History>,
        now: u64,
        focus: Focus,
    ) -> Result<Measurements> {
        crate::progress("tcp", ips.len());
        let tcp_start = Instant::now();
        let attempts: Vec<_> = stream::iter(ips.iter().copied())
            .map(|ip| async move { (ip, self.probe.tcp(ip, seeds.contains(&ip)).await) })
            .buffer_unordered(self.concurrency)
            .collect()
            .await;
        let tcp_scan_ms = ms(tcp_start.elapsed());
        let mut tcp = Vec::with_capacity(attempts.len());
        for (ip, result) in attempts {
            if let Some(history) = history.as_deref_mut() {
                history.record_tcp(ip, result.as_ref(), now);
            }
            tcp.extend(result);
        }
        let reachable = tcp.len();
        ensure!(
            reachable > 0,
            "no TCP candidate passed out of {} sampled IPs",
            ips.len()
        );

        tcp.sort_unstable_by_key(|route| {
            (route.median, route.attempts - route.successes, route.ip)
        });
        let mut verify_seeds = seeds.to_vec();
        if let Some(history) = history.as_ref() {
            verify_seeds.extend(
                ips.iter()
                    .copied()
                    .skip(seeds.len())
                    .take(prioritized)
                    .filter(|&ip| {
                        history.verified_recently(ip, now) && tcp.iter().any(|route| route.ip == ip)
                    })
                    .take(self.https_candidates / 4),
            );
        }
        let order = verification_order(&tcp, &verify_seeds, self.https_candidates);
        crate::progress("https", order.len());
        let mut https_attempted = order.len();
        let mut seen: HashSet<_> = order.iter().map(|&index| tcp[index].ip).collect();
        let (mut eligible, mut first_error) = self
            .verify_routes(
                order.iter().map(|&index| tcp[index]).collect(),
                &mut history,
                now,
            )
            .await;
        if focus == Focus::China && !preferred_ready(&eligible, self.finalists) {
            let pending: Vec<_> = tcp
                .iter()
                .copied()
                .filter(|route| seen.insert(route.ip))
                .collect();
            let mut extra_budget = self.https_candidates;
            for chunk in pending.chunks(16) {
                if extra_budget == 0 || preferred_ready(&eligible, self.finalists) {
                    break;
                }
                let take = chunk.len().min(extra_budget);
                https_attempted += take;
                extra_budget -= take;
                crate::progress("https", https_attempted);
                let (more, error) = self
                    .verify_routes(chunk[..take].to_vec(), &mut history, now)
                    .await;
                first_error = first_error.or(error);
                eligible.extend(more);
            }
        }
        if eligible.is_empty() {
            return Err(first_error.context("missing HTTPS verification result")?).context(
                format!(
                    "none of {https_attempted} shortlisted TCP candidates verified the HTTPS target"
                ),
            );
        }
        eligible.sort_unstable_by(|left, right| {
            focus
                .prefers(right.colo.as_deref())
                .cmp(&focus.prefers(left.colo.as_deref()))
                .then_with(|| left.ttfb.cmp(&right.ttfb))
                .then_with(|| {
                    (left.tcp.attempts - left.tcp.successes)
                        .cmp(&(right.tcp.attempts - right.tcp.successes))
                })
                .then_with(|| left.tcp.median.cmp(&right.tcp.median))
                .then_with(|| left.tcp.ip.cmp(&right.tcp.ip))
        });

        Ok(Measurements {
            reachable,
            tcp_scan_ms,
            https_attempted,
            eligible,
        })
    }

    pub async fn scan(
        &self,
        previous: Option<IpAddr>,
        history: Option<&mut History>,
        now: u64,
    ) -> Result<Report> {
        let started = Instant::now();
        crate::progress("discovery", "");
        let Screened {
            candidates,
            ipv4_subnets,
            screening,
            reachable,
            tcp_scan_ms,
            https_attempted,
            eligible,
            reference,
            place,
        } = self.screen(previous, history, now).await?;
        let focus = place.as_ref().map(Place::focus).unwrap_or(Focus::Any);
        let ordered = shortlist(
            &eligible,
            reference.map(|(index, _)| index),
            self.finalists,
            |colo| focus.prefers(colo),
        );
        let mut trials: Vec<_> = ordered
            .into_iter()
            .map(|index| Trial::new(&eligible[index]))
            .collect();
        let mut first_error = None;
        crate::progress("download", trials.len());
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
            comparisons: Vec::new(),
        };
        let selected = if reference.is_some() {
            self.confirm(&mut trials, &mut selection, focus).await?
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
        let selected = selected.or_else(|| {
            (focus == Focus::China)
                .then(|| {
                    results
                        .iter()
                        .find(|row| row.colos.iter().any(|colo| focus.prefers(Some(colo))))
                })
                .flatten()
                .map(|row| row.ip)
        });
        Ok(Report {
            schema_version: 2,
            measured_at_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
            origin: self.origin().to_owned(),
            locale: place,
            candidates,
            ipv4_subnets,
            screening,
            reachable,
            tcp_scan_ms,
            https_attempted,
            https_verified: eligible.len(),
            downloads_attempted,
            download_requests,
            tcp_attempts: self.attempts,
            download_bytes: self.download_bytes,
            download_window_ms: self.download_window_ms,
            elapsed_ms: ms(started.elapsed()),
            best_ip: best.ip,
            selected_ip: selected.unwrap_or(best.ip),
            selection,
            results,
        })
    }

    async fn verify_routes(
        &self,
        routes: Vec<TcpSample>,
        history: &mut Option<&mut History>,
        now: u64,
    ) -> (Vec<Eligible>, Option<anyhow::Error>) {
        let checks = stream::iter(routes)
            .map(|route| async move {
                let ip = route.ip;
                (ip, self.probe.verify(route).await)
            })
            .buffer_unordered(self.concurrency.min(MAX_HTTPS_CONCURRENCY))
            .collect::<Vec<_>>()
            .await;
        let mut eligible = Vec::with_capacity(checks.len());
        let mut first_error = None;
        for (ip, result) in checks {
            if let Some(history) = history.as_deref_mut() {
                history.record_https(ip, result.as_ref().ok(), now);
            }
            match result {
                Ok(route) => eligible.push(route),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        (eligible, first_error)
    }

    async fn confirm(
        &self,
        trials: &mut [Trial<'_>],
        selection: &mut Selection,
        focus: Focus,
    ) -> Result<Option<IpAddr>> {
        let mut alternatives: Vec<_> = trials
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(index, trial)| Some((index, trial.transfers.first()?.download_mbps())))
            .collect();
        if focus == Focus::China {
            alternatives.retain(|(index, _)| focus.prefers(trials[*index].route.colo.as_deref()));
        }
        alternatives.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        if alternatives.is_empty() {
            return Ok((!trials[0].transfers.is_empty()).then(|| trials[0].ip()));
        }
        let order: Vec<_> = std::iter::once(0)
            .chain(
                alternatives
                    .into_iter()
                    .take(self.challengers)
                    .map(|(index, _)| index),
            )
            .collect();
        let mut pairs: Vec<_> = order
            .iter()
            .skip(1)
            .map(|_| Vec::with_capacity(usize::from(self.confirm_rounds)))
            .collect();
        let mut speeds = vec![None; order.len()];
        for round in 0..self.confirm_rounds {
            crate::progress(
                "confirm",
                format_args!("{}/{}", round + 1, self.confirm_rounds),
            );
            for offset in 0..order.len() {
                let slot = (usize::from(round) + offset) % order.len();
                speeds[slot] = trials[order[slot]].run(&self.probe).await.ok();
            }
            for (&challenger_mbps, rounds) in speeds.iter().skip(1).zip(&mut pairs) {
                rounds.push(Pair {
                    reference_mbps: speeds[0],
                    challenger_mbps,
                });
            }
        }
        let mut comparisons: Vec<_> = order
            .iter()
            .skip(1)
            .zip(pairs)
            .map(|(&index, rounds)| {
                Comparison::evaluate(trials[index].ip(), rounds, self.min_gain_percent)
            })
            .collect();
        if focus == Focus::China && !focus.prefers(trials[0].route.colo.as_deref()) {
            for comparison in &mut comparisons {
                let required = comparison.pairs.len() / 2 + 1;
                if comparison.challenger_successes >= required
                    && trials.iter().any(|trial| {
                        trial.ip() == comparison.challenger_ip
                            && focus.prefers(trial.route.colo.as_deref())
                    })
                {
                    comparison.decision = Decision::ConfirmedGain;
                }
            }
        }
        let challenger = selection.choose(comparisons);
        ensure!(
            challenger.is_some() || !trials[0].transfers.is_empty(),
            "no route passed confirmation"
        );
        Ok(Some(challenger.unwrap_or_else(|| trials[0].ip())))
    }
}

struct Screened {
    candidates: usize,
    ipv4_subnets: usize,
    screening: Screening,
    reachable: usize,
    tcp_scan_ms: f64,
    https_attempted: usize,
    eligible: Vec<Eligible>,
    reference: Option<(usize, ReferenceSource)>,
    place: Option<Place>,
}

struct Measurements {
    reachable: usize,
    tcp_scan_ms: f64,
    https_attempted: usize,
    eligible: Vec<Eligible>,
}

fn preferred_ready(eligible: &[Eligible], wanted: usize) -> bool {
    eligible
        .iter()
        .filter(|route| Focus::China.prefers(route.colo.as_deref()))
        .count()
        >= wanted
}

fn full_screening(mode: &'static str, available_subnets: usize, candidates: usize) -> Screening {
    Screening {
        mode,
        available_subnets,
        prioritized: 0,
        explored: candidates,
        skipped: 0,
    }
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
            tcp_attempts: self.route.tcp.attempts,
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
