use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use tokio::{
    process::Command,
    sync::{Mutex, mpsc},
    time::interval,
};
use tracing::warn;
use url::Url;

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RepoAuth {
    Ssh {
        key_path: PathBuf,
    },
    AccessToken {
        username: Option<String>,
        password: String,
    },
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "name", rename_all = "snake_case")]
pub enum BuiltinOperation {
    Backup { from: PathBuf, to: PathBuf },
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct CustomOperation {
    pub shell: Option<String>,
    pub name: String,
    pub cmd: String,
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RepoOperation {
    Builtin(BuiltinOperation),
    Custom(CustomOperation),
}

pub enum RepoTrackStage {
    Polling,
    Fetching,
    Building,
}

pub struct RepoTracker {
    remote_repo_url: Url,
    remote_branch: String,
    interval: Duration,
    local_repo_path: PathBuf,
    local_branch: String,

    auth_envs: HashMap<&'static str, String>,

    track_stage: Mutex<RepoTrackStage>,
    before_fetch: Vec<RepoOperation>,
    build_cmd: Option<RepoOperation>,
    before_build: Vec<RepoOperation>,
    post_build: Vec<RepoOperation>,
}

impl RepoOperation {
    async fn execute(&self) -> Result<Output> {
        match self {
            RepoOperation::Builtin(builtin_operation) => match builtin_operation {
                BuiltinOperation::Backup { from, to } => {
                    if !from.exists() {
                        bail!("fail to backup, origin path doesn't exist")
                    }
                    let (from, to) = if from.is_dir() {
                        if !to.exists() {
                            tokio::fs::create_dir_all(to).await?;
                        }
                        (
                            format!("{}/*", from.display()),
                            format!("{}/", to.display()),
                        )
                    } else {
                        (from.display().to_string(), to.display().to_string())
                    };

                    let output = Command::new("cp")
                        .args(["-r", &from, &to])
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .output()
                        .await?;
                    Ok(output)
                }
            },
            RepoOperation::Custom(custom_operation) => {
                let origin_cmd = custom_operation.cmd.trim();
                let cwd = if let Some(cwd) = custom_operation.cwd.as_ref() {
                    cwd.clone()
                } else {
                    PathBuf::from(".")
                };
                let shell = if let Some(shell) = custom_operation.shell.as_ref() {
                    shell.clone()
                } else {
                    "bash".to_string()
                };
                let output = Command::new(shell)
                    .args(["-c", origin_cmd])
                    .current_dir(cwd)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .output()
                    .await?;
                Ok(output)
            }
        }
    }
}

impl RepoTracker {
    async fn check_remote_git_branch(
        url: &Url,
        branch: &str,
        auth_envs: &HashMap<&'static str, String>,
    ) -> Result<()> {
        let cmd = Command::new("git")
            .stderr(Stdio::piped())
            .envs(auth_envs)
            .args(["ls-remote", url.as_str(), branch])
            .spawn()?;
        let output = cmd.wait_with_output().await?;

        if !output.status.success() {
            bail!(
                "fail to access remote repo: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        }
        Ok(())
    }

    async fn build_auth_envs(auth: Option<RepoAuth>) -> Result<HashMap<&'static str, String>> {
        let mut envs = HashMap::new();
        if let Some(auth) = auth {
            match auth {
                RepoAuth::Ssh { key_path } => {
                    let ssh_command = format!(
                        "ssh -i \"{}\" -o StrictHostKeyChecking=accept-new -o IdentitiesOnly=yes",
                        key_path.display()
                    );
                    envs.insert("GIT_SSH_COMMAND", ssh_command);
                }
                RepoAuth::AccessToken { username, password } => {
                    envs.insert(
                        "APP_GIT_AUTH_USERNAME",
                        username.unwrap_or_else(|| "x-access-token".to_string()),
                    );
                    envs.insert("APP_GIT_AUTH_PASSWORD", password.to_string());
                    envs.insert("GIT_TERMINAL_PROMPT", "0".to_string());
                }
            }
        }
        Ok(envs)
    }

    pub async fn new(
        remote_repo_url: &str,
        remote_branch: &str,
        local_repo_path: &Path,
        local_branch: &str,
        remote_repo_auth: Option<RepoAuth>,
        interval: Duration,
    ) -> Result<Self> {
        let remote_repo_url = Url::parse(remote_repo_url)?;
        let auth_envs = Self::build_auth_envs(remote_repo_auth).await?;

        let cloned_remote_repo_url = remote_repo_url.clone();
        let (res_local, res_remote) = if local_repo_path.is_dir() {
            tokio::join!(
                Self::check_local_git_branch(local_repo_path, local_branch, &auth_envs),
                Self::check_remote_git_branch(&cloned_remote_repo_url, remote_branch, &auth_envs)
            )
        } else {
            tokio::join!(
                Self::clone_to_local(
                    &cloned_remote_repo_url,
                    local_repo_path,
                    local_branch,
                    &auth_envs
                ),
                Self::check_remote_git_branch(&cloned_remote_repo_url, remote_branch, &auth_envs)
            )
        };
        res_local.and(res_remote)?;

        let local_branch = local_branch.to_owned();
        let remote_branch = remote_branch.to_owned();
        let local_repo_path = local_repo_path.to_path_buf();

        Ok(Self {
            auth_envs,
            remote_repo_url,
            remote_branch,
            local_repo_path,
            local_branch,
            interval,
            track_stage: Mutex::new(RepoTrackStage::Polling),
            before_build: Vec::new(),
            before_fetch: Vec::new(),
            post_build: Vec::new(),
            build_cmd: None,
        })
    }

    pub fn set_post_build(&mut self, ops: Vec<RepoOperation>) {
        self.post_build = ops;
    }

    pub fn set_before_fetch(&mut self, ops: Vec<RepoOperation>) {
        self.before_fetch = ops;
    }

    pub fn set_before_build(&mut self, ops: Vec<RepoOperation>) {
        self.before_build = ops;
    }

    pub fn set_build_cmd(&mut self, op: Option<RepoOperation>) {
        self.build_cmd = op
    }

    async fn get_remote_branch_hash(&self) -> Result<String> {
        let output = self
            .run_ls_remote_cmd(&[self.remote_repo_url.as_str(), &self.remote_branch])
            .await?;
        if !output.status.success() {
            bail!(
                "fail to get remote branch status: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        }
        let output = String::from_utf8_lossy(&output.stdout);
        let hash_part = self.get_hash_part_from_ls_remote_output(&output)?;

        Ok(hash_part)
    }

    async fn get_local_branch_hash(&self) -> Result<String> {
        let output = self.run_git_rev_parse_cmd(&[&self.local_branch]).await?;
        if !output.status.success() {
            bail!(
                "fail to get local branch status: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        let hash_part = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok(hash_part)
    }

    async fn run_operations(&self) {
        for op in &self.before_fetch {
            let res = op.execute().await;
            warn_execution_error_if_fail(&res);
        }
        *self.track_stage.lock().await = RepoTrackStage::Fetching;
        if let Ok(_) = self
            .run_git_fetch_cmd(&[self.remote_repo_url.as_str(), &self.remote_branch])
            .await
            && let Ok(_) = self.run_git_hard_reset_cmd(&["FETCH_HEAD"]).await
        {
            for op in &self.before_build {
                let res = op.execute().await;
                warn_execution_error_if_fail(&res);
            }
            *self.track_stage.lock().await = RepoTrackStage::Building;
            if let Some(build_op) = &self.build_cmd {
                let res = build_op.execute().await;
                warn_execution_error_if_fail(&res);

                if let Ok(output) = res
                    && output.status.success()
                {
                    for op in &self.post_build {
                        let res = op.execute().await;
                        warn_execution_error_if_fail(&res);
                    }
                }
            }
            *self.track_stage.lock().await = RepoTrackStage::Polling;
        } else {
            warn!("fail to fetch remote repository");
        }
    }

    pub async fn poll_once(&self) {
        if let (Ok(remote_hash), Ok(local_hash)) =
            tokio::join!(self.get_remote_branch_hash(), self.get_local_branch_hash())
        {
            if remote_hash != local_hash {
                self.run_operations().await;
            }
        } else {
            warn!("fail to fetch remote or local repo info")
        }
    }

    async fn run_local_git_cmd(&self, args: &[&str]) -> Result<Output> {
        let output = Command::new("git")
            .envs(&self.auth_envs)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .current_dir(&self.local_repo_path)
            .output()
            .await?;
        if output.status.success() {
            Ok(output)
        } else {
            bail!("fail to run git command with args: {:?}", args)
        }
    }

    fn get_hash_part_from_ls_remote_output(&self, output: &str) -> Result<String> {
        let hash_part = output
            .split_whitespace()
            .next()
            .ok_or_else(|| anyhow!("no hash found in ls-remote output"))?
            .trim()
            .to_owned();
        Ok(hash_part)
    }

    async fn run_git_rev_parse_cmd(&self, args: &[&str]) -> Result<Output> {
        let args = [&["rev-parse"], args].concat();
        self.run_local_git_cmd(&args).await
    }

    async fn run_git_hard_reset_cmd(&self, args: &[&str]) -> Result<Output> {
        let args = [&["reset", "--hard"], args].concat();
        self.run_local_git_cmd(&args).await
    }

    async fn run_git_fetch_cmd(&self, args: &[&str]) -> Result<Output> {
        let args = [&["fetch"], args].concat();
        self.run_local_git_cmd(&args).await
    }

    async fn clone_to_local(
        remote_repo_url: &Url,
        local_repo_path: &Path,
        local_branch: &str,
        auth_envs: &HashMap<&'static str, String>,
    ) -> Result<()> {
        let output = Command::new("git")
            .args([
                "clone",
                "-b",
                local_branch,
                remote_repo_url.as_str(),
                &local_repo_path.to_string_lossy(),
            ])
            .envs(auth_envs)
            .stderr(Stdio::piped())
            .output()
            .await?;
        if !output.status.success() {
            bail!("fail to clone: {}", String::from_utf8_lossy(&output.stderr))
        }
        Ok(())
    }

    async fn check_local_git_branch(
        local_repo_path: &Path,
        local_branch: &str,
        auth_envs: &HashMap<&'static str, String>,
    ) -> Result<()> {
        let output = Command::new("git")
            .current_dir(local_repo_path)
            .stderr(Stdio::piped())
            .envs(auth_envs)
            .args([
                "show-ref",
                "--verify",
                &format!("refs/heads/{}", local_branch),
            ])
            .output()
            .await?;
        if !output.status.success() {
            bail!("git invalid: {}", String::from_utf8_lossy(&output.stderr))
        }

        Ok(())
    }

    async fn run_ls_remote_cmd(&self, args: &[&str]) -> Result<Output> {
        let args = [&["ls-remote"], args].concat();
        self.run_local_git_cmd(&args).await
    }

    pub async fn spawn_ticker_loop(&self, id: u32, tx: mpsc::Sender<u32>) -> Result<()> {
        let mut ticker = interval(self.interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            tx.send(id).await?;
        }
    }
}

fn warn_execution_error_if_fail(res: &Result<Output>) {
    if let Ok(output) = res {
        if !output.status.success() {
            warn!(
                "execute return error code {}, stderr:\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
    } else {
        warn!("fail to execute: {:?}", res);
    }
}
