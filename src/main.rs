mod cli;
mod probe;
mod ranges;
mod report;
mod sample;
mod scan;

use std::{io, path::Path, process::ExitCode, time::Duration};

use anyhow::Result;
use clap::Parser;

use crate::{
    cli::{Cli, Command},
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
        Command::Scan { options, output } => {
            let scanner = Scanner::new(options)?;
            let previous = output
                .as_deref()
                .and_then(|path| report::previous_ip(path, scanner.origin()));
            let result = scanner.scan(previous).await?;
            if let Some(path) = output {
                result.save(&path)?;
            }
            result.write(io::stdout().lock())
        }
        Command::Watch {
            options,
            interval,
            output,
        } => {
            let scanner = Scanner::new(options)?;
            tokio::select! {
                result = shutdown() => result?,
                () = watch(&scanner, &output, interval) => (),
            }
            Ok(())
        }
    }
}

async fn watch(scanner: &Scanner, output: &Path, interval: Duration) {
    let mut previous = report::previous_ip(output, scanner.origin());
    loop {
        let round = async {
            let result = scanner.scan(previous).await?;
            result.save(output)?;
            eprintln!(
                "{}  {}  {:.2} Mbps  {}",
                result.measured_at_unix,
                result.best_ip,
                result.results[0].download_mbps,
                output.display(),
            );
            Ok::<_, anyhow::Error>(result.best_ip)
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
