use std::path::PathBuf;

use serde::Deserialize;
use url::Url;

use crate::tracker::{RepoAuth, RepoOperation, RepoTracker};

#[derive(Debug, Deserialize)]
pub struct RirdConfig {
    trackers: Vec<TrackerConfig>,
}

#[derive(Debug, Deserialize)]
pub struct TrackerConfig {
    url: Url,
    remote_branch: String,
    local: PathBuf,
    local_branch: String,

    auth: Option<RepoAuth>,

    interval_secs: f64,

    #[serde(default)]
    before_fetch: Vec<RepoOperation>,
    #[serde(default)]
    build_cmd: Option<RepoOperation>,
    #[serde(default)]
    before_build: Vec<RepoOperation>,
    #[serde(default)]
    post_build: Vec<RepoOperation>,
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::{
        config::{RirdConfig, TrackerConfig},
        tracker::{BuiltinOperation::Backup, CustomOperation, RepoOperation},
    };

    #[test]
    fn test_tracker_config_deserialize() {
        let toml_docs = r#"[[trackers]]
        url = "ssh://git@example.com"
        remote_branch = "main"
        local = "some/"
        local_branch = "main"
        interval_secs = 15.5

        auth = { type = "access_token", username = "test", password = "test-password" }

        build_cmd = { type = "builtin", name = "backup" }

        before_fetch = [
        { type = "custom", name = "first-custom", cmd = "echo 'hello world'" }
        ]
"#;
        let configs: RirdConfig = toml::from_str(toml_docs).unwrap();
        let trackers = configs.trackers;
        assert_eq!(trackers.len(), 1);
        let config = &trackers[0];
        assert_eq!(&config.local_branch, "main");
        assert_eq!(&config.remote_branch, "main");
        assert_eq!(config.url.as_str(), "ssh://git@example.com");
        assert_eq!(config.build_cmd, Some(RepoOperation::Builtin(Backup)));
        assert_eq!(config.before_fetch.len(), 1);
        let before_fetch_op = &config.before_fetch[0];
        assert_eq!(
            before_fetch_op,
            &RepoOperation::Custom(CustomOperation {
                name: "first-custom".to_string(),
                cmd: "echo 'hello world'".to_string(),
                cwd: None
            })
        )
    }
}
