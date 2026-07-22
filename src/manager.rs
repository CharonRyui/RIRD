use anyhow::Result;
use std::{collections::HashMap, sync::Arc};
use tokio::sync::mpsc;
use tracing::warn;

use crate::tracker::RepoTracker;

pub struct RepoTrackManager {
    trackers: HashMap<u32, Arc<RepoTracker>>,
}

impl RepoTrackManager {
    pub fn new(trackers: Vec<RepoTracker>) -> Self {
        let trackers = trackers
            .into_iter()
            .enumerate()
            .map(|(i, tracker)| (i as u32, Arc::new(tracker)))
            .collect();
        Self { trackers }
    }

    pub async fn run_once(&self) -> Result<()> {
        for tracker in self.trackers.values() {
            tracker.poll_once().await?;
        }
        Ok(())
    }

    pub async fn run(&self) -> Result<()> {
        let (tx, mut rx) = mpsc::channel(1);

        for (&id, tracker) in &self.trackers {
            let tx = tx.clone();
            let tracker = tracker.clone();
            tokio::spawn(async move { tracker.spawn_ticker_loop(id, tx).await });
        }

        while let Some(id) = rx.recv().await {
            let tracker = self.trackers.get(&id).unwrap();
            if let Err(err) = tracker.poll_once().await {
                warn!("fail to poll repository: {:?}", err)
            }
        }
        Ok(())
    }
}
