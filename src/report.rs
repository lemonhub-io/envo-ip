use std::{
    fs::File,
    io::{Read, Write},
    net::IpAddr,
    path::Path,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

#[derive(Serialize)]
pub struct Report {
    pub schema_version: u8,
    pub measured_at_unix: u64,
    pub origin: String,
    pub candidates: usize,
    pub reachable: usize,
    pub downloads_attempted: usize,
    pub tcp_attempts: u8,
    pub download_bytes: u64,
    pub best_ip: IpAddr,
    pub results: Vec<RankedIp>,
}

#[derive(Serialize)]
pub struct RankedIp {
    pub ip: IpAddr,
    pub tcp_latency_ms: f64,
    pub tcp_successes: u8,
    pub download_ms: f64,
    pub download_mbps: f64,
}

#[derive(Deserialize)]
struct PreviousReport {
    origin: String,
    best_ip: IpAddr,
}

pub fn previous_ip(path: &Path, origin: &str) -> Option<IpAddr> {
    // Older snapshots are hints, so a missing or malformed file can be replaced.
    let mut snapshot = Vec::new();
    File::open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut snapshot)
        .ok()?;
    let previous: PreviousReport = serde_json::from_slice(&snapshot).ok()?;
    (previous.origin == origin).then_some(previous.best_ip)
}

impl Report {
    pub fn write(&self, mut writer: impl Write) -> Result<()> {
        serde_json::to_writer_pretty(&mut writer, self)?;
        writeln!(writer)?;
        writer.flush()?;
        Ok(())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut file = NamedTempFile::new_in(parent)
            .with_context(|| format!("creating a temporary report in {}", parent.display()))?;
        self.write(file.as_file_mut())?;
        file.as_file().sync_all()?;
        file.persist(path)
            .with_context(|| format!("publishing report to {}", path.display()))?;
        Ok(())
    }
}
