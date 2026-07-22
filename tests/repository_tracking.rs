use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rird::tracker::{BuiltinOperation, CustomOperation, RepoOperation, RepoTracker};
use url::Url;

struct TestRepository {
    root: PathBuf,
    remote: PathBuf,
    source: PathBuf,
}

impl TestRepository {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "rird-integration-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time precedes Unix epoch")
                .as_nanos(),
        ));
        let remote = root.join("remote.git");
        let source = root.join("source");

        fs::create_dir_all(&root).expect("create test repository root");
        git(
            &root,
            [
                "init",
                "--bare",
                remote.to_str().expect("UTF-8 remote path"),
            ],
        );
        git(
            &root,
            [
                "clone",
                remote.to_str().expect("UTF-8 remote path"),
                "source",
            ],
        );
        git(&source, ["checkout", "-b", "main"]);
        write_and_commit(&source, "version.txt", "one\n", "initial version");
        git(&source, ["push", "-u", "origin", "main"]);

        Self {
            root,
            remote,
            source,
        }
    }

    fn remote_url(&self) -> String {
        Url::from_file_path(&self.remote)
            .expect("remote path converts to file URL")
            .to_string()
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git<const N: usize>(cwd: &Path, args: [&str; N]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run git command");
    assert!(
        output.status.success(),
        "git command failed: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
    );
}

fn write_and_commit(repository: &Path, path: &str, contents: &str, message: &str) {
    fs::write(repository.join(path), contents).expect("write repository file");
    git(repository, ["add", path]);
    git(
        repository,
        [
            "-c",
            "user.name=Rird Integration Test",
            "-c",
            "user.email=rird-test@example.invalid",
            "commit",
            "-m",
            message,
        ],
    );
}

fn operation(name: &str, cwd: &Path) -> RepoOperation {
    RepoOperation::Custom(CustomOperation {
        shell: None,
        name: name.to_owned(),
        cmd: format!("printf '%s\\n' '{name}' >> hooks.log"),
        cwd: Some(cwd.to_path_buf()),
    })
}

#[tokio::test]
async fn clones_missing_local_repository_on_configure() {
    let fixture = TestRepository::new();
    let local = fixture.root.join("local");

    let _tracker = RepoTracker::new(
        &fixture.remote_url(),
        "main",
        &local,
        "main",
        None,
        Duration::from_secs(60),
    )
    .await
    .expect("configure tracker with an empty local path");

    assert_eq!(
        fs::read_to_string(local.join("version.txt")).expect("read cloned file"),
        "one\n"
    );
    git(&local, ["show-ref", "--verify", "refs/heads/main"]);
}

#[tokio::test]
async fn polls_remote_changes_resets_local_checkout_and_runs_hooks_in_order() {
    let fixture = TestRepository::new();
    let local = fixture.root.join("local");
    let mut tracker = RepoTracker::new(
        &fixture.remote_url(),
        "main",
        &local,
        "main",
        None,
        Duration::from_secs(60),
    )
    .await
    .expect("configure tracker");

    tracker.set_before_fetch(vec![operation("before-fetch", &local)]);
    tracker.set_before_build(vec![operation("before-build", &local)]);
    tracker.set_build_cmd(Some(operation("build", &local)));
    tracker.set_post_build(vec![operation("post-build", &local)]);

    write_and_commit(&fixture.source, "version.txt", "two\n", "update version");
    git(&fixture.source, ["push", "origin", "main"]);

    tracker.poll_once().await.unwrap();

    assert_eq!(
        fs::read_to_string(local.join("version.txt")).expect("read synchronized file"),
        "two\n"
    );
    assert_eq!(
        fs::read_to_string(local.join("hooks.log")).expect("read hook log"),
        "before-fetch\nbefore-build\nbuild\npost-build\n"
    );
}

#[tokio::test]
async fn backup_copies_all_directory_contents_with_literal_paths() {
    let fixture = TestRepository::new();
    let local = fixture.root.join("local");
    let source = fixture.root.join("backup source [literal]");
    let destination = fixture.root.join("backup destination");
    fs::create_dir_all(source.join("nested/empty")).expect("create backup source");
    fs::write(source.join("visible.txt"), "visible\n").expect("write visible backup file");
    fs::write(source.join(".hidden"), "hidden\n").expect("write hidden backup file");
    fs::write(source.join("nested/value.txt"), "nested\n").expect("write nested backup file");

    let mut tracker = RepoTracker::new(
        &fixture.remote_url(),
        "main",
        &local,
        "main",
        None,
        Duration::from_secs(60),
    )
    .await
    .expect("configure tracker");
    tracker.set_build_cmd(Some(RepoOperation::Builtin(BuiltinOperation::Backup {
        from: source,
        to: destination.clone(),
    })));

    write_and_commit(&fixture.source, "version.txt", "two\n", "trigger backup");
    git(&fixture.source, ["push", "origin", "main"]);

    tracker.poll_once().await.expect("run backup");

    assert_eq!(
        fs::read_to_string(destination.join("visible.txt")).expect("read visible backup file"),
        "visible\n"
    );
    assert_eq!(
        fs::read_to_string(destination.join(".hidden")).expect("read hidden backup file"),
        "hidden\n"
    );
    assert_eq!(
        fs::read_to_string(destination.join("nested/value.txt")).expect("read nested backup file"),
        "nested\n"
    );
    assert!(destination.join("nested/empty").is_dir());
}

#[tokio::test]
async fn backup_failure_is_reported_and_blocks_post_build_hooks() {
    let fixture = TestRepository::new();
    let local = fixture.root.join("local");
    let mut tracker = RepoTracker::new(
        &fixture.remote_url(),
        "main",
        &local,
        "main",
        None,
        Duration::from_secs(60),
    )
    .await
    .expect("configure tracker");
    tracker.set_build_cmd(Some(RepoOperation::Builtin(BuiltinOperation::Backup {
        from: fixture.root.join("missing source"),
        to: fixture.root.join("backup destination"),
    })));
    tracker.set_post_build(vec![operation("post-build", &local)]);

    write_and_commit(
        &fixture.source,
        "version.txt",
        "two\n",
        "trigger failed backup",
    );
    git(&fixture.source, ["push", "origin", "main"]);

    let error = tracker.poll_once().await.expect_err("backup should fail");

    assert!(error.to_string().contains("origin path doesn't exist"));
    assert!(!local.join("hooks.log").exists());
}
