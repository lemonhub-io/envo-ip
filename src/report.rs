use std::{
    fs::File,
    io::{Read, Write},
    net::IpAddr,
    path::Path,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{region::Place, selection::Selection};

#[derive(Serialize)]
pub struct Report {
    pub schema_version: u8,
    pub measured_at_unix: u64,
    pub origin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<Place>,
    pub candidates: usize,
    pub ipv4_subnets: usize,
    pub screening: Screening,
    pub reachable: usize,
    pub tcp_scan_ms: f64,
    pub https_attempted: usize,
    pub https_verified: usize,
    pub downloads_attempted: usize,
    pub download_requests: usize,
    pub tcp_attempts: u8,
    pub download_bytes: u64,
    pub download_window_ms: u64,
    pub elapsed_ms: f64,
    pub best_ip: IpAddr,
    pub selected_ip: IpAddr,
    pub selection: Selection,
    pub results: Vec<RankedIp>,
}

#[derive(Serialize)]
pub struct Screening {
    pub mode: &'static str,
    pub available_subnets: usize,
    pub prioritized: usize,
    pub explored: usize,
    pub skipped: usize,
}

#[derive(Serialize)]
pub struct RankedIp {
    pub ip: IpAddr,
    pub tcp_latency_ms: f64,
    pub tcp_successes: u8,
    pub tcp_attempts: u8,
    pub https_latency_ms: f64,
    pub colos: Vec<String>,
    pub download_ms: f64,
    pub download_mbps: f64,
    pub ttfb_ms: f64,
    pub body_mbps: Option<f64>,
    pub median_download_bytes: u64,
    pub download_attempts: u8,
    pub download_successes: u8,
    pub window_limited: u8,
}

#[derive(Deserialize)]
struct PreviousReport {
    origin: String,
    best_ip: IpAddr,
    selected_ip: Option<IpAddr>,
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
    (previous.origin == origin).then_some(previous.selected_ip.unwrap_or(previous.best_ip))
}

impl Report {
    pub fn write(&self, mut writer: impl Write) -> Result<()> {
        serde_json::to_writer_pretty(&mut writer, self)?;
        writeln!(writer)?;
        writer.flush()?;
        Ok(())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        save_snapshot(path, |file| self.write(file))
    }
}

pub fn save_snapshot(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = NamedTempFile::new_in(parent)
        .with_context(|| format!("creating a temporary file in {}", parent.display()))?;
    write(file.as_file_mut())?;
    file.as_file().sync_all()?;
    file.persist(path)
        .with_context(|| format!("publishing {}", path.display()))?;
    Ok(())
}
