use std::{
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, StatusCode, Url, header, redirect, retry};
use tokio::{net::TcpStream, time::timeout};

const CLOUDFLARE_DOWNLOAD: &str = "https://speed.cloudflare.com/__down";

pub struct Probe {
    url: Url,
    pub origin: String,
    port: u16,
    attempts: u8,
    connect_timeout: Duration,
    download_timeout: Duration,
    bytes: u64,
}

pub struct TcpSample {
    pub ip: IpAddr,
    pub median: Duration,
    pub successes: u8,
}

pub struct DownloadSample {
    pub tcp: TcpSample,
    pub elapsed: Duration,
}

impl Probe {
    pub fn new(
        custom_url: Option<&str>,
        attempts: u8,
        connect_timeout: Duration,
        download_timeout: Duration,
        bytes: u64,
    ) -> Result<Self> {
        let mut url = Url::parse(custom_url.unwrap_or(CLOUDFLARE_DOWNLOAD))
            .context("invalid download URL")?;
        ensure!(
            url.scheme() == "https" && url.domain().is_some(),
            "download URL must use HTTPS and a DNS hostname"
        );
        ensure!(
            url.username().is_empty() && url.password().is_none(),
            "download URL must exclude user information"
        );
        if custom_url.is_none() {
            url.query_pairs_mut()
                .append_pair("bytes", &bytes.to_string());
        }
        let port = url.port_or_known_default().context("missing HTTPS port")?;
        Ok(Self {
            origin: url.origin().ascii_serialization(),
            url,
            port,
            attempts,
            connect_timeout,
            download_timeout,
            bytes,
        })
    }

    pub async fn tcp(&self, ip: IpAddr) -> Option<TcpSample> {
        let addr = SocketAddr::new(ip, self.port);
        let required = usize::from(self.attempts / 2 + 1);
        let mut times = Vec::with_capacity(usize::from(self.attempts));
        for attempt in 1..=self.attempts {
            let start = Instant::now();
            if let Ok(Ok(_)) = timeout(self.connect_timeout, TcpStream::connect(addr)).await {
                times.push(start.elapsed());
            }
            if times.len() + usize::from(self.attempts - attempt) < required {
                return None;
            }
        }
        times.sort_unstable();
        let middle = times.len() / 2;
        let median = if times.len() % 2 == 0 {
            (times[middle - 1] + times[middle]) / 2
        } else {
            times[middle]
        };
        Some(TcpSample {
            ip,
            median,
            successes: times.len() as u8,
        })
    }

    pub async fn download(&self, tcp: TcpSample) -> Result<DownloadSample> {
        let addr = SocketAddr::new(tcp.ip, self.port);
        let host = self.url.domain().context("missing HTTPS hostname")?;
        let client = Client::builder()
            .resolve(host, addr)
            .no_proxy()
            .https_only(true)
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .pool_max_idle_per_host(0)
            .timeout(self.download_timeout)
            .build()?;

        let started = Instant::now();
        let mut response = client
            .get(self.url.clone())
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        ensure!(
            response.remote_addr() == Some(addr),
            "unexpected HTTPS peer address"
        );
        ensure!(
            response.status() == StatusCode::OK,
            "HTTP {}",
            response.status()
        );
        if let Some(encoding) = response.headers().get(header::CONTENT_ENCODING) {
            ensure!(
                encoding.as_bytes().eq_ignore_ascii_case(b"identity"),
                "unexpected content encoding"
            );
        }
        if let Some(length) = response.content_length() {
            ensure!(length >= self.bytes, "response has only {length} bytes");
        }

        let mut remaining = self.bytes;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)?
        {
            remaining = remaining.saturating_sub(chunk.len() as u64);
            if remaining == 0 {
                return Ok(DownloadSample {
                    tcp,
                    elapsed: started.elapsed(),
                });
            }
        }
        bail!("response ended after {} bytes", self.bytes - remaining)
    }
}
