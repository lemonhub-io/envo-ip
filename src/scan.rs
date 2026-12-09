use std::{
    cmp::Reverse,
    net::IpAddr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream};

use crate::{
    cli::{Family, ScanOptions},
    probe::{Probe, TcpSample},
    ranges::RangeSource,
    report::{RankedIp, Report},
    sample,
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
}

impl Scanner {
    pub fn new(options: ScanOptions) -> Result<Self> {
        let probe = Probe::new(
            options.url.as_deref(),
            options.attempts,
            Duration::from_millis(options.connect_timeout_ms),
            Duration::from_secs(options.download_timeout_secs),
            options.download_bytes,
        )?;
        Ok(Self {
            ranges: RangeSource::new(options.ranges)?,
            probe,
            family: options.family,
            samples: usize::from(options.samples),
            concurrency: usize::from(options.concurrency),
            finalists: usize::from(options.finalists),
            attempts: options.attempts,
            download_bytes: options.download_bytes,
        })
    }

    pub fn origin(&self) -> &str {
        &self.probe.origin
    }

    pub async fn scan(&self, previous: Option<IpAddr>) -> Result<Report> {
        let ranges = self.ranges.load(self.family).await?;
        let previous =
            previous.filter(|ip| self.samples > 1 && ranges.iter().any(|range| range.contains(ip)));
        let ips = sample::candidates(&ranges, self.samples, previous);
        let candidates = ips.len();
        let mut tcp: Vec<TcpSample> = stream::iter(ips)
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
        let downloads_attempted = self.finalists.min(reachable);
        tcp.sort_unstable_by_key(|sample| (Reverse(sample.successes), sample.median, sample.ip));
        if downloads_attempted > 1
            && previous.is_some()
            && let Some(index) = tcp.iter().position(|sample| Some(sample.ip) == previous)
            && index >= downloads_attempted
        {
            // Keep the incumbent in contention while testing new routes.
            tcp.swap(index, downloads_attempted - 1);
        }

        let mut downloads = Vec::with_capacity(downloads_attempted);
        let mut first_error = None;
        for sample in tcp.into_iter().take(downloads_attempted) {
            let ip = sample.ip;
            match self.probe.download(sample).await {
                Ok(download) => downloads.push(download),
                Err(error) => {
                    first_error.get_or_insert_with(|| error.context(format!("download via {ip}")));
                }
            }
        }
        downloads.sort_unstable_by_key(|sample| (sample.elapsed, sample.tcp.median, sample.tcp.ip));
        let Some(best) = downloads.first() else {
            return Err(first_error.unwrap_or_else(|| anyhow::anyhow!("no download completed")))
                .context(format!("all {downloads_attempted} HTTPS downloads failed"));
        };
        let best_ip = best.tcp.ip;
        let results = downloads
            .into_iter()
            .map(|sample| RankedIp {
                ip: sample.tcp.ip,
                tcp_latency_ms: sample.tcp.median.as_secs_f64() * 1_000.0,
                tcp_successes: sample.tcp.successes,
                download_ms: sample.elapsed.as_secs_f64() * 1_000.0,
                download_mbps: self.download_bytes as f64 * 8_000.0
                    / sample.elapsed.as_nanos().max(1) as f64,
            })
            .collect();
        Ok(Report {
            schema_version: 1,
            measured_at_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
            origin: self.origin().to_owned(),
            candidates,
            reachable,
            downloads_attempted,
            tcp_attempts: self.attempts,
            download_bytes: self.download_bytes,
            best_ip,
            results,
        })
    }
}
