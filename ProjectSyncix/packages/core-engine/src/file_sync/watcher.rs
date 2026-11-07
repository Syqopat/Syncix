//! Starting the file watcher.

use notify::{Event, RecursiveMode, Watcher};
use std::path::Path;
use std::time::{Duration, Instant};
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

/// Changes to a file, held until the file has been quiet for a moment.
///
/// Linux reports a save while it is still happening: the truncate comes first, the data
/// after. Read at once, the file was empty or cut short, so a script could be sent to
/// Studio empty and a data file was taken for broken JSON. Windows reports once the
/// write is done, so this never showed there.
pub(super) struct Settling {
    wait: Duration,
    events: Vec<(Event, Instant)>,
}

impl Settling {
    pub(super) fn new(wait: Duration) -> Self {
        Settling { wait, events: Vec::new() }
    }

    pub(super) fn hold(&mut self, event: Event) {
        self.events.retain(|(held, _)| held.paths != event.paths);
        self.events.push((event, Instant::now()));
    }

    pub(super) fn forget(&mut self, paths: &[std::path::PathBuf]) {
        self.events.retain(|(held, _)| !held.paths.iter().any(|p| paths.contains(p)));
    }

    pub(super) fn ripe(&mut self) -> Vec<Event> {
        let now = Instant::now();
        let (ripe, waiting): (Vec<_>, Vec<_>) = self
            .events
            .drain(..)
            .partition(|(_, at)| now.duration_since(*at) >= self.wait);
        self.events = waiting;
        ripe.into_iter().map(|(event, _)| event).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{DataChange, EventKind, ModifyKind};

    fn modified(path: &str) -> Event {
        Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any))).add_path(path.into())
    }

    #[test]
    fn a_save_is_handed_on_once_after_the_file_goes_quiet() {
        let mut settling = Settling::new(Duration::from_millis(30));
        settling.hold(modified("/p/src/A.server.lua"));
        settling.hold(modified("/p/src/A.server.lua"));
        settling.hold(modified("/p/src/B.server.lua"));
        assert!(settling.ripe().is_empty());

        std::thread::sleep(Duration::from_millis(40));
        let ripe = settling.ripe();
        assert_eq!(ripe.len(), 2);
        assert!(settling.ripe().is_empty());
    }

    #[test]
    fn a_deleted_file_takes_its_held_change_with_it() {
        let mut settling = Settling::new(Duration::from_millis(0));
        settling.hold(modified("/p/src/A.lua"));
        settling.hold(modified("/p/src/B.lua"));
        settling.forget(&["/p/src/A.lua".into()]);
        let ripe = settling.ripe();
        assert_eq!(ripe.len(), 1);
        assert_eq!(ripe[0].paths[0], std::path::PathBuf::from("/p/src/B.lua"));
    }
}
