use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

pub struct FileWatcher {
    inner: Mutex<Option<RecommendedWatcher>>,
    ignore_until: Arc<Mutex<u128>>,
}

impl FileWatcher {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
            ignore_until: Arc::new(Mutex::new(0)),
        }
    }

    pub fn start(&self, path: &Path, sender: flume::Sender<PathBuf>) -> Result<(), String> {
        let path = path.to_path_buf();
        let watched_path = path.clone();
        let ignore_until = self.ignore_until.clone();
        let mut watcher =
            notify::recommended_watcher(move |result: Result<Event, notify::Error>| {
                let Ok(event) = result else { return };
                if !event
                    .paths
                    .iter()
                    .any(|candidate| candidate == &watched_path)
                {
                    return;
                }
                if !matches!(
                    event.kind,
                    EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
                ) {
                    return;
                }
                if let Some(ignore_until) = ignore_until.lock().ok()
                    && now_ms() < *ignore_until
                {
                    return;
                }
                let _ = sender.send(watched_path.clone());
            })
            .map_err(|error| error.to_string())?;
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(&path);
        watcher
            .watch(directory, RecursiveMode::NonRecursive)
            .map_err(|error| error.to_string())?;
        *self
            .inner
            .lock()
            .map_err(|_| "file watcher lock poisoned".to_string())? = Some(watcher);
        Ok(())
    }

    pub fn note_saved(&self) {
        if let Ok(mut ignore_until) = self.ignore_until.lock() {
            *ignore_until = now_ms() + 1500;
        }
    }
}

impl Default for FileWatcher {
    fn default() -> Self {
        Self::new()
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}
