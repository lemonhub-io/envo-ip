use std::{net::IpAddr, path::PathBuf, time::Duration};

use clap::{Args, Parser, Subcommand, ValueEnum, value_parser};

#[derive(Parser)]
#[command(version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Read or write Envo IP's managed hosts entries
    Hosts {
        #[command(subcommand)]
        command: crate::hosts::Command,
    },
    /// Discover and optimize GitHub service routes
    Github {
        #[command(subcommand)]
        command: crate::github::Command,
    },
    /// Run one scan and print the ranking as JSON
    Scan {
        #[command(flatten)]
        options: ScanOptions,
        #[command(flatten)]
        mapping: HostsOptions,
        /// Also save the ranking to this file
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Run immediately and repeat after each interval
    Watch {
        #[command(flatten)]
        options: ScanOptions,
        #[command(flatten)]
        mapping: HostsOptions,
        /// Time between completion of one scan and start of the next
        #[arg(long, default_value = "30m", value_parser = interval)]
        interval: Duration,
        /// File to update after each successful scan
        #[arg(long, default_value = "envo.json")]
        output: PathBuf,
    },
    /// Remove Envo IP mappings from the hosts file
    ClearHosts {
        /// Hostname to remove from Envo IP mappings or omit to remove all
        #[arg(long = "host", value_name = "HOSTNAME", value_parser = crate::hosts::hostname)]
        hosts: Vec<String>,
        /// Hosts file to edit instead of the system file
        #[arg(long, value_name = "PATH")]
        hosts_file: Option<PathBuf>,
    },
}

#[derive(Args)]
pub struct HostsOptions {
    /// Map this hostname to the winning IP after each successful scan
    #[arg(long = "host", value_name = "HOSTNAME", value_parser = crate::hosts::hostname)]
    pub hosts: Vec<String>,
    /// Hosts file to edit instead of the system file
    #[arg(long, value_name = "PATH", requires = "hosts")]
    pub hosts_file: Option<PathBuf>,
}

#[derive(Args)]
pub struct ScanOptions {
    /// Address families to sample
    #[arg(long, value_enum, default_value = "ipv4")]
    pub family: Family,
    /// Read CIDRs or IPs from a file instead of the Cloudflare list
    #[arg(long)]
    pub ranges: Option<PathBuf>,
    /// HTTPS download URL with a DNS hostname
    #[arg(long)]
    pub url: Option<String>,
    /// Limit samples for the selected address families
    #[arg(long, value_parser = value_parser!(u16).range(1..=16384))]
    pub samples: Option<u16>,
    /// Store measured subnet history in this file
    #[arg(long, value_name = "PATH")]
    pub history: Option<PathBuf>,
    /// Maximum number of candidates after history has been collected
    #[arg(long, default_value_t = 1024, value_parser = value_parser!(u16).range(1..=16384))]
    pub warm_samples: u16,
    /// Refresh broad coverage even when history is available
    #[arg(long)]
    pub full_scan: bool,
    /// Maximum number of simultaneous TCP probes
    #[arg(long, default_value_t = 256, value_parser = value_parser!(u16).range(1..=256))]
    pub concurrency: u16,
    /// TCP connection attempts per IP
    #[arg(long, default_value_t = 1, value_parser = value_parser!(u8).range(1..=9))]
    pub attempts: u8,
    /// Deadline per TCP connection in milliseconds
    #[arg(long, default_value_t = 750, value_parser = value_parser!(u64).range(1..=60000))]
    pub connect_timeout_ms: u64,
    /// Deadline for verifying the target over HTTPS in milliseconds
    #[arg(long, default_value_t = 3000, value_parser = value_parser!(u64).range(1..=60000))]
    pub https_timeout_ms: u64,
    /// Maximum number of TCP candidates to verify over HTTPS
    #[arg(long, default_value_t = 64, value_parser = value_parser!(u16).range(1..=1024))]
    pub https_candidates: u16,
    /// Maximum number of IPs to download from
    #[arg(long, default_value_t = 6, value_parser = value_parser!(u8).range(1..=64))]
    pub finalists: u8,
    /// Maximum number of payload bytes per download
    #[arg(long, default_value_t = 4 * 1024 * 1024, value_parser = value_parser!(u64).range(1..=64 * 1024 * 1024))]
    pub download_bytes: u64,
    /// Body observation window in milliseconds or zero to require the full payload
    #[arg(long, default_value_t = 1500, value_parser = value_parser!(u64).range(0..=600000))]
    pub download_window_ms: u64,
    /// Deadline per HTTPS download in seconds
    #[arg(long, default_value_t = 12, value_parser = value_parser!(u64).range(1..=600))]
    pub download_timeout_secs: u64,
    /// Explicit reference IP from the selected ranges
    #[arg(long)]
    pub baseline: Option<IpAddr>,
    /// Maximum number of finalists to retest against the reference
    #[arg(long, default_value_t = 3, value_parser = value_parser!(u8).range(1..=8))]
    pub challengers: u8,
    /// Number of paired reference and challenger retests
    #[arg(long, default_value_t = 3, value_parser = value_parser!(u8).range(1..=9))]
    pub confirm_rounds: u8,
    /// Minimum median paired speed gain required to replace a working reference
    #[arg(long, default_value_t = 10, value_parser = value_parser!(u16).range(0..=1000))]
    pub min_gain_percent: u16,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Family {
    Ipv4,
    Ipv6,
    Dual,
}

pub fn interval(raw: &str) -> Result<Duration, String> {
    let duration = humantime::parse_duration(raw).map_err(|error| error.to_string())?;
    if duration < Duration::from_secs(1) {
        return Err("interval must be at least 1s".into());
    }
    Ok(duration)
}
