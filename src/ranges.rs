use std::{
    fs::File,
    io::Read,
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use ipnet::IpNet;
use reqwest::{Client, StatusCode, redirect};
use serde::Deserialize;

use crate::cli::Family;

const CLOUDFLARE_IPS: &str = "https://api.cloudflare.com/client/v4/ips";
const MAX_LIST_BYTES: usize = 1024 * 1024;

pub enum RangeSource {
    Cloudflare(Client),
    File(PathBuf),
}

impl RangeSource {
    pub fn new(file: Option<PathBuf>) -> Result<Self> {
        if let Some(file) = file {
            return Ok(Self::File(file));
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self::Cloudflare(client))
    }

    pub async fn load(&self, family: Family) -> Result<Vec<IpNet>> {
        let mut ranges = match self {
            Self::Cloudflare(client) => cloudflare_ranges(client)
                .await
                .context("fetching Cloudflare IP ranges")?,
            Self::File(path) => file_ranges(path)
                .with_context(|| format!("reading ranges from {}", path.display()))?,
        };
        ranges.retain(|range| match family {
            Family::Ipv4 => matches!(range, IpNet::V4(_)),
            Family::Ipv6 => matches!(range, IpNet::V6(_)),
            Family::Dual => true,
        });
        ensure!(
            !ranges.is_empty(),
            "no IP ranges match the requested family"
        );
        // Normalize overlapping ranges so that every sampled IP is tested once.
        Ok(IpNet::aggregate(&ranges))
    }
}

#[derive(Deserialize)]
struct CloudflareResponse {
    success: bool,
    result: Option<CloudflareRanges>,
}

#[derive(Deserialize)]
struct CloudflareRanges {
    ipv4_cidrs: Vec<ipnet::Ipv4Net>,
    ipv6_cidrs: Vec<ipnet::Ipv6Net>,
}

async fn cloudflare_ranges(client: &Client) -> Result<Vec<IpNet>> {
    let mut response = client.get(CLOUDFLARE_IPS).send().await?;
    ensure!(
        response.status() == StatusCode::OK,
        "HTTP {}",
        response.status()
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= MAX_LIST_BYTES,
            "IP list too large"
        );
        body.extend_from_slice(&chunk);
    }

    let parsed: CloudflareResponse = serde_json::from_slice(&body)?;
    ensure!(
        parsed.success,
        "Cloudflare reported an unsuccessful request"
    );
    let result = parsed.result.context("Cloudflare IP list is missing")?;
    Ok(result
        .ipv4_cidrs
        .into_iter()
        .map(IpNet::V4)
        .chain(result.ipv6_cidrs.into_iter().map(IpNet::V6))
        .collect())
}

fn file_ranges(path: &Path) -> Result<Vec<IpNet>> {
    let mut text = String::new();
    File::open(path)?
        .take((MAX_LIST_BYTES + 1) as u64)
        .read_to_string(&mut text)?;
    ensure!(text.len() <= MAX_LIST_BYTES, "IP list too large");

    text.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let value = line.split('#').next().unwrap_or_default().trim();
            (!value.is_empty()).then_some((index + 1, value))
        })
        .map(|(line, value)| {
            value
                .parse::<IpNet>()
                .or_else(|_| value.parse::<IpAddr>().map(IpNet::from))
                .with_context(|| format!("invalid IP or CIDR on line {line}"))
        })
        .collect()
}
