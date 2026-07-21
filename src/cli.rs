use std::path::PathBuf;

use anyhow::Result;

use clap::Parser;

use crate::{config::RirdConfig, manager::RepoTrackManager, tracker::RepoTracker};

#[derive(Debug, Parser)]
pub struct CliArgs {
    #[arg(long, short)]
    config: PathBuf,

    #[arg(long)]
    once: bool,
}

pub async fn run_cli() -> Result<()> {
    let cmd = CliArgs::parse();
    let trackers = {
        let data = tokio::fs::read(cmd.config).await?;
        let config: RirdConfig = toml::from_slice(&data)?;
        config
            .trackers
            .into_iter()
            .map(RepoTracker::try_from)
            .collect::<Result<Vec<_>>>()?
    };

    let manager = RepoTrackManager::new(trackers);
    manager.run().await?;

    Ok(())
}
