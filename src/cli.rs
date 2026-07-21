use std::path::PathBuf;

use anyhow::Result;

use clap::Parser;
use tokio::task::JoinSet;

use crate::{
    config::{RirdConfig, tracker_from_config},
    manager::RepoTrackManager,
};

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

        let mut futures = JoinSet::new();
        config.trackers.into_iter().for_each(|tracker| {
            futures.spawn(async move { tracker_from_config(tracker).await });
        });
        futures
            .join_all()
            .await
            .into_iter()
            .collect::<Result<Vec<_>>>()?
    };

    let manager = RepoTrackManager::new(trackers);
    manager.run_once().await?;

    if !cmd.once {
        manager.run().await?;
    }

    Ok(())
}
