use std::{
    io::Write,
    net::{IpAddr, SocketAddr},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use reqwest::{Client, StatusCode, Url, header, redirect, retry};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use tokio::{
    net::lookup_host,
    process::Command,
    sync::Semaphore,
    time::{Instant, timeout},
};

use super::catalog::{Meta, ProbeKind, Target};

const META_URL: &str = "https://api.github.com/meta";
const RELEASE_URL: &str =
    "https://github.com/cli/cli/releases/download/v2.78.0/gh_2.78.0_linux_amd64.tar.gz";
pub const DOWNLOAD_BYTES: usize = 128 * 1024;
const MAX_META_BYTES: usize = 8 * 1024 * 1024;
const DNS_URL: &str = "https://cloudflare-dns.com/dns-query";

#[derive(Clone, Copy, Serialize)]
pub struct Sample {
    pub elapsed_ms: f64,
    pub ttfb_ms: Option<f64>,
    pub bytes: usize,
    pub status: Option<u16>,
}

pub struct Prober {
    deadline: Duration,
    permits: Semaphore,
    downloads: Semaphore,
    known_hosts: Option<NamedTempFile>,
}

impl Prober {
    pub fn new(deadline: Duration, concurrency: usize, meta: &Meta) -> Result<Self> {
        let key = meta.ssh_keys.iter().find_map(|key| {
            let mut fields = key.split_ascii_whitespace();
            if fields.next()? != "ssh-ed25519" {
                return None;
            }
            fields.next().filter(|value| {
                value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'+' | b'='))
            })
        });
        let known_hosts = if let Some(key) = key {
            let mut file = NamedTempFile::new()?;
            writeln!(file, "envo-github ssh-ed25519 {key}")?;
            Some(file)
        } else {
            None
        };
        Ok(Self {
            deadline,
            permits: Semaphore::new(concurrency),
            downloads: Semaphore::new(1),
            known_hosts,
        })
    }

    pub async fn measure(
        &self,
        target: &Target,
        url: Option<&Url>,
        ip: IpAddr,
        body: bool,
    ) -> Result<Sample> {
        let _download = if body {
            Some(self.downloads.acquire().await?)
        } else {
            None
        };
        let _permit = self.permits.acquire().await?;
        timeout(self.deadline, async {
            if target.probe == ProbeKind::Ssh {
                return self.ssh(ip, 443).await;
            }
            let url = url.context("missing HTTPS probe URL")?;
            self.http(target.probe, url, ip, body).await
        })
        .await
        .context("GitHub probe timed out")?
    }

    pub async fn verify_git_ssh(&self, ip: IpAddr) -> Result<Sample> {
        let _permit = self.permits.acquire().await?;
        timeout(self.deadline, self.ssh(ip, 22))
            .await
            .context("SSH port 22 probe timed out")?
    }

    pub async fn verify_web(&self, ip: IpAddr) -> Result<()> {
        let _permit = self.permits.acquire().await?;
        let url = Url::parse("https://github.com/")?;
        timeout(self.deadline, self.http(ProbeKind::Http, &url, ip, false)).await??;
        Ok(())
    }

    async fn http(&self, kind: ProbeKind, url: &Url, ip: IpAddr, body: bool) -> Result<Sample> {
        let addr = SocketAddr::new(ip, 443);
        let client = client(Some((
            url.domain().context("missing GitHub hostname")?,
            addr,
        )))?;
        let mut request = client
            .get(url.clone())
            .header(header::ACCEPT_ENCODING, "identity");
        if body {
            request = request.header(header::RANGE, format!("bytes=0-{}", DOWNLOAD_BYTES - 1));
        } else if matches!(kind, ProbeKind::Download | ProbeKind::Release) {
            request = request.header(header::RANGE, "bytes=0-0");
        }
        let start = Instant::now();
        let mut response = request.send().await.map_err(reqwest::Error::without_url)?;
        let ttfb_ms = ms(start.elapsed());
        ensure!(
            response.remote_addr() == Some(addr),
            "unexpected GitHub peer address"
        );
        let status = response.status();
        let headers = response.headers();
        let accepted = match kind {
            ProbeKind::Http => status.is_success() || status.is_redirection(),
            ProbeKind::Git => {
                status == StatusCode::OK
                    && headers.get(header::CONTENT_TYPE).is_some_and(|value| {
                        value
                            .as_bytes()
                            .starts_with(b"application/x-git-upload-pack-advertisement")
                    })
            }
            ProbeKind::Download | ProbeKind::Release => {
                status == StatusCode::OK || status == StatusCode::PARTIAL_CONTENT
            }
            ProbeKind::Registry => {
                (status.is_success() || status == StatusCode::UNAUTHORIZED)
                    && (headers.contains_key("docker-distribution-api-version")
                        || headers.contains_key(header::WWW_AUTHENTICATE))
            }
            ProbeKind::Reachability => {
                status.is_success()
                    || status.is_redirection()
                    || matches!(status.as_u16(), 400 | 401 | 403 | 404 | 405)
            }
            ProbeKind::Ssh => false,
        };
        ensure!(accepted, "unexpected response HTTP {status}");
        let mut bytes = 0;
        if body {
            ensure!(
                headers
                    .get(header::CONTENT_ENCODING)
                    .is_none_or(|value| value.as_bytes().eq_ignore_ascii_case(b"identity")),
                "unexpected content encoding"
            );
            while bytes < DOWNLOAD_BYTES {
                let chunk = response
                    .chunk()
                    .await
                    .map_err(reqwest::Error::without_url)?
                    .context("GitHub payload ended before the sample completed")?;
                bytes = (bytes + chunk.len()).min(DOWNLOAD_BYTES);
            }
        }
        Ok(Sample {
            elapsed_ms: if body { ms(start.elapsed()) } else { ttfb_ms },
            ttfb_ms: Some(ttfb_ms),
            bytes,
            status: Some(status.as_u16()),
        })
    }

    async fn ssh(&self, ip: IpAddr, port: u16) -> Result<Sample> {
        let known = self
            .known_hosts
            .as_ref()
            .context("GitHub's public SSH host key is unavailable")?;
        let known_path = known.path().display().to_string().replace('\\', "/");
        let start = Instant::now();
        #[cfg(windows)]
        let mut command = {
            let win = std::env::var_os("SystemRoot").context("missing SystemRoot")?;
            let ssh = std::path::PathBuf::from(win).join("System32/OpenSSH/ssh.exe");
            ensure!(
                ssh.is_file(),
                "enable the Windows OpenSSH Client optional feature"
            );
            let mut command = Command::new(ssh);
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
            command
        };
        #[cfg(not(windows))]
        let mut command = Command::new("ssh");
        let output = command
            .kill_on_drop(true)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .args([
                "-F",
                "none",
                "-T",
                "-v",
                "-o",
                "HostKeyAlias=envo-github",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "GlobalKnownHostsFile=none",
                "-o",
                "BatchMode=yes",
                "-o",
                "IdentityAgent=none",
                "-o",
                "PreferredAuthentications=none",
                "-o",
                "PubkeyAuthentication=no",
                "-o",
                "PasswordAuthentication=no",
                "-o",
                "KbdInteractiveAuthentication=no",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "HostKeyAlgorithms=ssh-ed25519",
            ])
            .arg("-o")
            .arg(format!("UserKnownHostsFile=\"{known_path}\""))
            .arg("-p")
            .arg(port.to_string())
            .arg(format!("git@{ip}"))
            .output()
            .await
            .context("running OpenSSH to verify the GitHub host key")?;
        let output = String::from_utf8_lossy(&output.stderr);
        ensure!(
            output.contains("Host 'envo-github' is known and matches the ED25519 host key")
                && output.contains("Permission denied (publickey)"),
            "GitHub SSH host verification did not complete"
        );
        Ok(Sample {
            elapsed_ms: ms(start.elapsed()),
            ttfb_ms: None,
            bytes: 0,
            status: None,
        })
    }
}

pub async fn fetch_meta(api_hint: Option<IpAddr>) -> Result<Meta> {
    // Prefer the system resolver, then try the last verified API route.
    match request_meta(None).await {
        Ok(meta) => Ok(meta),
        Err(error) => match api_hint {
            Some(ip) => request_meta(Some(ip))
                .await
                .context(format!("GitHub Meta direct request failed: {error:#}")),
            None => Err(error),
        },
    }
}

async fn request_meta(ip: Option<IpAddr>) -> Result<Meta> {
    timeout(Duration::from_secs(8), async {
        let mut response = client(ip.map(|ip| ("api.github.com", SocketAddr::new(ip, 443))))?
            .get(META_URL)
            .header(header::ACCEPT, "application/vnd.github+json")
            .send()
            .await?
            .error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= MAX_META_BYTES,
                "GitHub Meta response is too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&bytes)?)
    })
    .await
    .context("GitHub Meta request timed out")?
}

pub async fn release_probe_url(web_hint: Option<IpAddr>) -> Result<Url> {
    timeout(Duration::from_secs(6), async {
        let response = client(web_hint.map(|ip| ("github.com", SocketAddr::new(ip, 443))))?
            .get(RELEASE_URL)
            .send()
            .await?;
        ensure!(
            response.status().is_redirection(),
            "GitHub returned no release redirect"
        );
        let location = response
            .headers()
            .get(header::LOCATION)
            .context("missing release redirect")?
            .to_str()?;
        let url = Url::parse(location).map_err(|_| anyhow::anyhow!("invalid release redirect"))?;
        ensure!(
            url.scheme() == "https"
                && url.domain() == Some("release-assets.githubusercontent.com")
                && url.port_or_known_default() == Some(443)
                && url.username().is_empty()
                && url.password().is_none(),
            "unexpected release asset host"
        );
        Ok(url)
    })
    .await
    .context("GitHub release request timed out")?
}

pub async fn resolve(domain: &str) -> Vec<IpAddr> {
    match timeout(Duration::from_secs(4), lookup_host((domain, 443))).await {
        Ok(Ok(iter)) => iter.map(|addr| addr.ip()).collect(),
        _ => Vec::new(),
    }
}

#[derive(Deserialize)]
struct DnsAnswer {
    #[serde(rename = "type")]
    kind: u16,
    data: String,
}

#[derive(Deserialize)]
struct DnsResponse {
    #[serde(rename = "Status")]
    status: u16,
    #[serde(rename = "Answer", default)]
    answers: Vec<DnsAnswer>,
}

pub async fn resolve_https(domain: &str, kind: u16) -> Result<Vec<IpAddr>> {
    timeout(Duration::from_secs(4), async {
        let mut url = Url::parse(DNS_URL)?;
        url.query_pairs_mut()
            .append_pair("name", domain)
            .append_pair("type", &kind.to_string());
        let mut response = client(None)?
            .get(url)
            .header(header::ACCEPT, "application/dns-json")
            .send()
            .await?
            .error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= 64 * 1024,
                "DNS response too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        let response: DnsResponse = serde_json::from_slice(&bytes)?;
        ensure!(
            response.status == 0,
            "DNS response status {}",
            response.status
        );
        Ok(response
            .answers
            .into_iter()
            .filter(|answer| answer.kind == kind)
            .filter_map(|answer| answer.data.parse().ok())
            .collect())
    })
    .await
    .context("DNS over HTTPS timed out")?
}

fn client(pinned: Option<(&str, SocketAddr)>) -> Result<Client> {
    let mut builder = Client::builder()
        .user_agent("envo-github")
        .no_proxy()
        .https_only(true)
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .pool_max_idle_per_host(0);
    if let Some((host, addr)) = pinned {
        builder = builder.resolve(host, addr);
    }
    Ok(builder.build()?)
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}
