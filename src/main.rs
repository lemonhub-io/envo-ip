mod cli;
mod github;
mod history;
mod hosts;
mod probe;
mod ranges;
mod region;
mod report;
mod sample;
mod scan;
mod selection;

use std::{
    io,
    net::IpAddr,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, ensure};
use clap::Parser;

use crate::{
    cli::{Cli, Command},
    history::History,
    hosts::{HostsFile, Mapping},
    report::Report,
    scan::Scanner,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("envo: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Hosts { command } => hosts::run(command),
        Command::Github { command } => github::run(command).await,
        Command::Scan {
            mut options,
            mapping,
            output,
        } => {
            let history_path = options.history.take();
            let scanner = Scanner::new(options)?;
            let mapping = Mapping::new(mapping.hosts_file, mapping.hosts, output.as_deref())?;
            let mut history = open_history(&scanner, history_path, output.as_deref())?;
            let previous = output
                .as_deref()
                .and_then(|path| report::previous_ip(path, scanner.origin()));
            let result = scan(&scanner, previous, history.as_mut()).await?;
            publish(&result, output.as_deref(), mapping.as_ref())?;
            result.write(io::stdout().lock())
        }
        Command::Watch {
            mut options,
            mapping,
            interval,
            output,
        } => {
            let history_path = options.history.take();
            let scanner = Scanner::new(options)?;
            let mapping = Mapping::new(mapping.hosts_file, mapping.hosts, Some(&output))?;
            let history = open_history(&scanner, history_path, Some(&output))?;
            tokio::select! {
                result = shutdown() => result?,
                () = watch(&scanner, &output, interval, mapping.as_ref(), history) => (),
            }
            Ok(())
        }
        Command::ClearHosts { hosts, hosts_file } => HostsFile::new(hosts_file)?.clear(&hosts),
    }
}

fn progress(stage: &str, detail: impl std::fmt::Display) {
    if std::env::var_os("ENVO_DESKTOP_PROGRESS").as_deref() == Some(std::ffi::OsStr::new("1")) {
        eprintln!("envo-progress:{stage}:{detail}");
    }
}

fn open_history(
    scanner: &Scanner,
    explicit: Option<PathBuf>,
    output: Option<&Path>,
) -> Result<Option<History>> {
    if !scanner.supports_history() {
        ensure!(
            explicit.is_none(),
            "history requires discovery from the public Cloudflare IPv4 ranges"
        );
        return Ok(None);
    }
    if let Some(path) = explicit {
        return Ok(Some(History::open(path, scanner.origin(), output)?));
    }
    let Some(output) = output else {
        return Ok(None);
    };
    match History::open(History::sidecar(output), scanner.origin(), Some(output)) {
        Ok(history) => Ok(Some(history)),
        Err(error) => {
            eprintln!("envo: route history unavailable: {error:#}");
            Ok(None)
        }
    }
}

async fn scan(
    scanner: &Scanner,
    previous: Option<IpAddr>,
    mut history: Option<&mut History>,
) -> Result<Report> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let report = scanner.scan(previous, history.as_deref_mut(), now).await;
    if let Some(history) = history
        && let Err(error) = history.save(now)
    {
        eprintln!("envo: could not save route history: {error:#}");
    }
    report
}

fn publish(result: &Report, output: Option<&Path>, mapping: Option<&Mapping>) -> Result<()> {
    if let Some(path) = output {
        result.save(path)?;
    }
    if let Some(mapping) = mapping {
        mapping.apply(result.selected_ip)?;
    }
    Ok(())
}

async fn watch(
    scanner: &Scanner,
    output: &Path,
    interval: Duration,
    mapping: Option<&Mapping>,
    mut history: Option<History>,
) {
    let mut previous = report::previous_ip(output, scanner.origin());
    loop {
        let round = async {
            let result = scan(scanner, previous, history.as_mut()).await?;
            publish(&result, Some(output), mapping)?;
            let selected = result
                .results
                .iter()
                .find(|row| row.ip == result.selected_ip)
                .expect("the selected IP has a successful measurement");
            eprintln!(
                "{}  {}  {:.2} Mbps  {}",
                result.measured_at_unix,
                selected.ip,
                selected.download_mbps,
                output.display(),
            );
            Ok::<_, anyhow::Error>(result.selected_ip)
        };
        match round.await {
            Ok(ip) => previous = Some(ip),
            Err(error) => eprintln!(
                "envo: {error:#}  retry in {}",
                humantime::format_duration(interval)
            ),
        }
        tokio::time::sleep(interval).await;
    }
}

pub async fn shutdown() -> io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}
