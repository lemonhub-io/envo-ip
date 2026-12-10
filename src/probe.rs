use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Response, StatusCode, Url, header, redirect, retry};
use tokio::{
    net::{TcpStream, lookup_host},
    time::{Instant, timeout, timeout_at},
};

use crate::cli::ScanOptions;

const CLOUDFLARE_DOWNLOAD: &str = "https://speed.cloudflare.com/__down";
const MIN_WINDOW_BYTES: u64 = 32 * 1024;
const MIN_BODY_TIMING: Duration = Duration::from_millis(10);

pub struct Probe {
    url: Url,
    probe_url: Url,
    host: String,
    pub origin: String,
    port: u16,
    attempts: u8,
    connect_timeout: Duration,
    https_timeout: Duration,
    download_timeout: Duration,
    window: Option<Duration>,
    bytes: u64,
    custom: bool,
}

#[derive(Clone, Copy)]
pub struct TcpSample {
    pub ip: IpAddr,
    pub median: Duration,
    pub successes: u8,
    pub attempts: u8,
}

pub struct Eligible {
    pub tcp: TcpSample,
    pub ttfb: Duration,
    pub colo: Option<String>,
}

pub struct Transfer {
    pub bytes: u64,
    pub elapsed: Duration,
    pub ttfb: Duration,
    pub duration_limited: bool,
    pub colo: Option<String>,
}

impl Transfer {
    pub fn download_mbps(&self) -> f64 {
        mbps(self.bytes, self.elapsed)
    }

    pub fn body_mbps(&self) -> Option<f64> {
        let duration = self.elapsed.saturating_sub(self.ttfb);
        (duration >= MIN_BODY_TIMING).then(|| mbps(self.bytes, duration))
    }
}

fn mbps(bytes: u64, elapsed: Duration) -> f64 {
    bytes as f64 * 8_000.0 / elapsed.as_nanos().max(1) as f64
}

impl Probe {
    pub fn new(options: &ScanOptions) -> Result<Self> {
        let mut url = Url::parse(options.url.as_deref().unwrap_or(CLOUDFLARE_DOWNLOAD))
            .context("invalid download URL")?;
        ensure!(url.scheme() == "https", "download URL must use HTTPS");
        let host = url
            .domain()
            .context("download URL must use a DNS hostname")?
            .to_owned();
        ensure!(
            url.username().is_empty() && url.password().is_none(),
            "download URL must exclude user information"
        );
        let custom = options.url.is_some();
        let mut probe_url = url.clone();
        if !custom {
            url.query_pairs_mut()
                .append_pair("bytes", &options.download_bytes.to_string());
            probe_url.query_pairs_mut().append_pair("bytes", "0");
        }
        Ok(Self {
            origin: url.origin().ascii_serialization(),
            port: url.port_or_known_default().context("missing HTTPS port")?,
            url,
            probe_url,
            host,
            attempts: options.attempts,
            connect_timeout: Duration::from_millis(options.connect_timeout_ms),
            https_timeout: Duration::from_millis(options.https_timeout_ms),
            download_timeout: Duration::from_secs(options.download_timeout_secs),
            window: (options.download_window_ms > 0)
                .then(|| Duration::from_millis(options.download_window_ms)),
            bytes: options.download_bytes,
            custom,
        })
    }

    pub async fn system_ips(&self) -> Vec<IpAddr> {
        match timeout(
            self.https_timeout,
            lookup_host((self.host.as_str(), self.port)),
        )
        .await
        {
            Ok(Ok(addresses)) => addresses.map(|addr| addr.ip()).collect(),
            _ => Vec::new(),
        }
    }

    pub async fn tcp(&self, ip: IpAddr, control: bool) -> Option<TcpSample> {
        let addr = SocketAddr::new(ip, self.port);
        // Give known routes a second chance before discarding the comparison reference.
        let attempts = if control {
            self.attempts.max(3)
        } else {
            self.attempts
        };
        let required = usize::from(attempts / 2 + 1);
        let mut times = Vec::with_capacity(usize::from(attempts));
        for attempt in 1..=attempts {
            let start = Instant::now();
            if let Ok(Ok(_)) = timeout(self.connect_timeout, TcpStream::connect(addr)).await {
                times.push(start.elapsed());
            }
            if times.len() + usize::from(attempts - attempt) < required {
                return None;
            }
        }
        times.sort_unstable();
        let mid = times.len() / 2;
        let median = (times[(times.len() - 1) / 2] + times[mid]) / 2;
        Some(TcpSample {
            ip,
            median,
            successes: times.len() as u8,
            attempts,
        })
    }

    pub async fn verify(&self, tcp: TcpSample) -> Result<Eligible> {
        let addr = SocketAddr::new(tcp.ip, self.port);
        let client = self.client(addr)?;
        let mut request = client.get(self.probe_url.clone());
        if self.custom {
            request = request.header(header::RANGE, "bytes=0-0");
        }
        let start = Instant::now();
        let response = timeout(self.https_timeout, request.send())
            .await
            .context("HTTPS verification timed out")?
            .map_err(reqwest::Error::without_url)?;
        let ttfb = start.elapsed();
        ensure_peer(&response, addr)?;
        let status = response.status();
        ensure!(
            status == StatusCode::OK
                || (self.custom && status == StatusCode::PARTIAL_CONTENT)
                || (!self.custom && status == StatusCode::NO_CONTENT),
            "HTTP {status}"
        );
        Ok(Eligible {
            tcp,
            ttfb,
            colo: colo(&response),
        })
    }

    pub async fn download(&self, ip: IpAddr) -> Result<Transfer> {
        let addr = SocketAddr::new(ip, self.port);
        let client = self.client(addr)?;
        let start = Instant::now();
        let deadline = start + self.download_timeout;
        let mut response = timeout_at(deadline, client.get(self.url.clone()).send())
            .await
            .context("HTTPS request timed out")?
            .map_err(reqwest::Error::without_url)?;
        let headers = Instant::now();
        ensure_peer(&response, addr)?;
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

        let stop = self
            .window
            .map_or(deadline, |window| deadline.min(headers + window));
        let min_bytes = self.bytes.min(MIN_WINDOW_BYTES);
        let mut bytes = 0;
        let limited = loop {
            match timeout_at(stop, response.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    bytes = (bytes + chunk.len() as u64).min(self.bytes);
                    if bytes == self.bytes {
                        break false;
                    }
                }
                Ok(Ok(None)) => bail!("response ended after {bytes} bytes"),
                Ok(Err(error)) => return Err(error.without_url().into()),
                Err(_) if self.window.is_some() && bytes >= min_bytes => break true,
                Err(_) => bail!("download window ended after {bytes} bytes"),
            }
        };
        Ok(Transfer {
            bytes,
            elapsed: start.elapsed(),
            ttfb: headers.duration_since(start),
            duration_limited: limited,
            colo: colo(&response),
        })
    }

    fn client(&self, addr: SocketAddr) -> Result<Client> {
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::ACCEPT_ENCODING,
            header::HeaderValue::from_static("identity"),
        );
        Ok(Client::builder()
            .resolve(&self.host, addr)
            .no_proxy()
            .https_only(true)
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .pool_max_idle_per_host(0)
            .default_headers(headers)
            .build()?)
    }
}

fn ensure_peer(response: &Response, expected: SocketAddr) -> Result<()> {
    ensure!(
        response.remote_addr() == Some(expected),
        "unexpected HTTPS peer address"
    );
    Ok(())
}

fn colo(response: &Response) -> Option<String> {
    let ray = response.headers().get("cf-ray")?.to_str().ok()?;
    let (_, suffix) = ray.rsplit_once('-')?;
    (suffix.len() == 3 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then(|| suffix.to_ascii_uppercase())
}
