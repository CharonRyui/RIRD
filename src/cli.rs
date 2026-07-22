use std::{env, path::PathBuf};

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

    #[arg(hide = true, long)]
    internal_git_ask_pass: Option<String>,
}

fn handle_git_ask_pass(prompt: &str) -> Result<()> {
    if prompt.to_lowercase().contains("password") {
        println!("{}", env::var("APP_GIT_AUTH_USERNAME")?);
    } else if prompt.to_lowercase().contains("username") {
        println!("{}", env::var("APP_GIT_AUTH_PASSWORD")?);
    }
    Ok(())
}

pub async fn run_cli() -> Result<()> {
    let cmd = CliArgs::parse();

    if let Some(prompt) = cmd.internal_git_ask_pass {
        handle_git_ask_pass(&prompt)?;
        return Ok(());
    }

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
