use std::{
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use tokio::{
    process::Command,
    runtime::Handle,
    time::{MissedTickBehavior, interval},
};
use url::Url;

pub enum RepoAuth {
    Ssh {
        key_path: PathBuf,
    },
    AccessToken {
        username: Option<String>,
        password: String,
    },
}

pub struct RepoTracker {
    remote_repo_url: Url,
    remote_branch: String,
    interval: Duration,
    local_repo_path: PathBuf,
    local_branch: String,
}

impl RepoAuth {
    pub fn ssh(key_path: &Path) -> Self {
        let key_path = key_path.to_path_buf();
        Self::Ssh { key_path }
    }

    pub fn access_key(username: Option<String>, password: &String) -> Self {
        let password = password.to_owned();
        Self::AccessToken { username, password }
    }
}

impl RepoTracker {
    pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(30);

    fn rewrite_remote_url_with_token(url: &Url, username: &str, password: &str) -> Result<Url> {
        let parts: Vec<_> = url.as_str().split_inclusive("://").collect();
        if parts.len() < 2 {
            bail!("access token via invalid protocol");
        }

        let token_str = format!("{}:{}", username, password);
        let new_url = format!("{}{}{}", parts[0], token_str, parts[1..].join(""));
        let new_url = new_url.parse().unwrap();

        Ok(new_url)
    }

    async fn check_remote_git_branch(url: &Url, branch: &str) -> Result<()> {
        let cmd = Command::new("git")
            .stderr(Stdio::piped())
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

    pub fn new(
        remote_repo_url: &str,
        remote_branch: &str,
        local_repo_path: &Path,
        local_branch: &str,
        remote_repo_auth: Option<RepoAuth>,
        interval: Duration,
    ) -> Result<Self> {
        let mut remote_repo_url = Url::parse(remote_repo_url)?;
        if let Some(RepoAuth::AccessToken { username, password }) = &remote_repo_auth {
            remote_repo_url = Self::rewrite_remote_url_with_token(
                &remote_repo_url,
                username.as_ref().map_or_else(|| "_", |s| s.as_str()),
                password,
            )?;
        }

        let handle = Handle::current();
        let cloned_remote_repo_url = remote_repo_url.clone();
        handle.block_on(async move {
            let (res_local, res_remote) = tokio::join!(
                Self::check_local_git_branch(local_repo_path, local_branch),
                Self::check_remote_git_branch(&cloned_remote_repo_url, remote_branch)
            );
            res_local.and(res_remote)
        })?;

        let local_branch = local_branch.to_owned();
        let remote_branch = remote_branch.to_owned();
        let local_repo_path = local_repo_path.to_path_buf();
        Ok(Self {
            remote_repo_url,
            remote_branch,
            local_repo_path,
            local_branch,
            interval,
        })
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

    pub async fn start_poll_remote(&self) {
        let mut ticker = interval(self.interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if let (Ok(remote_hash), Ok(local_hash)) =
                tokio::join!(self.get_remote_branch_hash(), self.get_local_branch_hash())
            {
                if remote_hash != local_hash {
                    if let Ok(_) = self
                        .run_git_fetch_cmd(&[self.remote_repo_url.as_str(), &self.remote_branch])
                        .await
                        && let Ok(_) = self.run_git_hard_reset_cmd(&["FETCH_HEAD"]).await
                    {
                    } else {
                        // TODO: Warn fail to fetch here
                    }
                }
            } else {
                // TODO: Warning fail to get remote hash here
            }
        }
    }

    async fn run_local_git_cmd(&self, args: &[&str]) -> Result<Output> {
        let output = Command::new("git")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .current_dir(&self.local_repo_path)
            .output()
            .await?;
        Ok(output)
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

    async fn check_local_git_branch(local_repo_path: &Path, local_branch: &str) -> Result<()> {
        let cmd = Command::new("git")
            .current_dir(local_repo_path)
            .stderr(Stdio::piped())
            .args([
                "show-ref",
                "--verify",
                &format!("refs/heads/{}", local_branch),
            ])
            .spawn()?;
        let output = cmd.wait_with_output().await?;
        if !output.status.success() {
            bail!("git invalid: {}", String::from_utf8_lossy(&output.stderr))
        }

        Ok(())
    }

    async fn run_ls_remote_cmd(&self, args: &[&str]) -> Result<Output> {
        let args = [&["ls-remote"], args].concat();
        self.run_local_git_cmd(&args).await
    }
}
