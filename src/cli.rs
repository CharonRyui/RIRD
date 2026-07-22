use std::{
    env,
    path::{Path, PathBuf},
};

use anyhow::Result;

use clap::{Args, Parser, Subcommand};
use tokio::task::JoinSet;

use crate::{
    config::{RirdConfig, tracker_from_config},
    logging,
    manager::RepoTrackManager,
};

#[derive(Debug, Parser)]
struct CliArgs {
    #[command(subcommand)]
    command: CliCommand,

    #[arg(hide = true, long)]
    internal_git_ask_pass: Option<String>,
}

#[derive(Debug, Subcommand)]
enum CliCommand {
    Run(RunArgs),
    Daemon(DaemonArgs),
    InternalGitAskPass(InternalGitAskPassArgs),
}

#[derive(Debug, Args)]
struct RunArgs {
    #[arg(long, short)]
    config: PathBuf,
}

#[derive(Debug, Args)]
struct InternalGitAskPassArgs {
    #[arg(long, short)]
    prompt: String,
}

#[derive(Debug, Args)]
struct DaemonArgs {
    #[arg(long, short)]
    config: PathBuf,
}

fn handle_git_ask_pass(prompt: &str) -> Result<()> {
    if prompt.to_lowercase().contains("username") {
        println!("{}", env::var("APP_GIT_AUTH_USERNAME")?);
    } else if prompt.to_lowercase().contains("password") {
        println!("{}", env::var("APP_GIT_AUTH_PASSWORD")?);
    }
    Ok(())
}

async fn init_manager(config: &Path) -> Result<RepoTrackManager> {
    let trackers = {
        let data = tokio::fs::read(config).await?;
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
    Ok(manager)
}

pub async fn run_cli() -> Result<()> {
    let cmd = CliArgs::parse();

    match cmd.command {
        CliCommand::Run(run_args) => {
            let _guard = logging::init_tracing();
            let manager = init_manager(&run_args.config).await?;
            manager.run_once().await?;
        }
        CliCommand::Daemon(daemon_args) => {
            let _guard = logging::init_tracing();
            let manager = init_manager(&daemon_args.config).await?;
            manager.run_once().await?;
            manager.run().await?;
        }
        CliCommand::InternalGitAskPass(internal_git_ask_pass_args) => {
            let prompt = internal_git_ask_pass_args.prompt;
            handle_git_ask_pass(&prompt)?;
        }
    }
    Ok(())
}
