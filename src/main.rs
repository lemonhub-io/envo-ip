mod cli;
mod hosts;
mod probe;
mod ranges;
mod report;
mod sample;
mod scan;
mod selection;

use std::{io, path::Path, process::ExitCode, time::Duration};

use anyhow::Result;
use clap::Parser;

use crate::{
    cli::{Cli, Command},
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
        Command::Scan {
            options,
            mapping,
            output,
        } => {
            let scanner = Scanner::new(options)?;
            let mapping = Mapping::new(mapping.hosts_file, mapping.hosts, output.as_deref())?;
            let previous = output
                .as_deref()
                .and_then(|path| report::previous_ip(path, scanner.origin()));
            let result = scanner.scan(previous).await?;
            publish(&result, output.as_deref(), mapping.as_ref())?;
            result.write(io::stdout().lock())
        }
        Command::Watch {
            options,
            mapping,
            interval,
            output,
        } => {
            let scanner = Scanner::new(options)?;
            let mapping = Mapping::new(mapping.hosts_file, mapping.hosts, Some(&output))?;
            tokio::select! {
                result = shutdown() => result?,
                () = watch(&scanner, &output, interval, mapping.as_ref()) => (),
            }
            Ok(())
        }
        Command::ClearHosts { hosts, hosts_file } => HostsFile::new(hosts_file)?.clear(&hosts),
    }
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

async fn watch(scanner: &Scanner, output: &Path, interval: Duration, mapping: Option<&Mapping>) {
    let mut previous = report::previous_ip(output, scanner.origin());
    loop {
        let round = async {
            let result = scanner.scan(previous).await?;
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

async fn shutdown() -> io::Result<()> {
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
