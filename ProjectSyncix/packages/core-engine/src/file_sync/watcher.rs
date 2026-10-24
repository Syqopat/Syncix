//! Starting the file watcher.

use notify::{Event, RecursiveMode, Watcher};
use std::path::Path;
use tracing::{error, info, warn};

/// The operating system's watcher, or a polling one when it cannot start.
///
/// On Linux every inotify user shares a small instance limit (128 by default); with a few
/// editors open it runs out, the watcher failed to start, and its task panicked without a
/// word: nothing saved on disk reached Studio again. Polling is slower but keeps the sync.
pub(super) fn open_watcher(
    tx: std::sync::mpsc::Sender<notify::Result<Event>>,
    path: &Path,
) -> Option<Box<dyn Watcher + Send>> {
    let native = notify::recommended_watcher(tx.clone())
        .and_then(|mut w| w.watch(path, RecursiveMode::Recursive).map(|_| w));
    match native {
        Ok(w) => {
            info!("File system watcher started: {}", path.display());
            return Some(Box::new(w));
        }
        Err(e) => warn!(
            "The system file watcher could not start ({}); checking the sync folder every second instead. \
             On Linux, raising fs.inotify.max_user_instances and fs.inotify.max_user_watches brings instant updates back.",
            e
        ),
    }
    let config = notify::Config::default().with_poll_interval(std::time::Duration::from_secs(1));
    let polled = notify::PollWatcher::new(tx, config)
        .and_then(|mut w| w.watch(path, RecursiveMode::Recursive).map(|_| w));
    match polled {
        Ok(w) => {
            info!("Polling file watcher started: {}", path.display());
            Some(Box::new(w))
        }
        Err(e) => {
            error!("No file watcher could start ({}): changes on disk will not reach Studio.", e);
            None
        }
    }
}
