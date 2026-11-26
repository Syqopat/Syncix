mod files;
mod identity;
mod own_writes;
mod settings;
mod trash;

pub(crate) use files::*;
pub(crate) use identity::*;
pub(crate) use own_writes::*;
pub(crate) use settings::*;
pub(crate) use trash::*;

use crate::model::{DataModel, InstanceNode};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// RECORD OF OUR OWN WRITES
//
// Problem: when the disk writer wrote a file, the watcher took it for a USER
// change and applied it to the model again. Because the event queue lags,
// the watcher sometimes read the OLD version of the file and rolled the model back.
//
// Observed result: an attribute added on disk sometimes stayed and sometimes vanished
// (one disappeared while another stayed) — the behaviour depended on a race condition.
//
// Fix: we note the content of every file we write. When the watcher reads a file
// whose content equals what we last wrote, there is nothing new to learn and it is skipped.
// No time window is used; because the comparison is by content,
// late events are filtered correctly too.
// ---------------------------------------------------------------------------


// ---------------------------------------------------------------------------
// RECORD OF OUR OWN DELETIONS
//
// The deletion-side counterpart of the write log. The reconciler deletes files
// while rewriting the tree; if the watcher took those for user deletions it would destroy
// existing objects. So file deletion events used to be ignored entirely — but then
// deleting a file in the editor did nothing, and the file reappeared a few hundred
// milliseconds later.
//
// The fix mirrors the write side: we note the paths we delete. If a deletion event
// reaching the watcher is on this list it is ours and is skipped; otherwise the user
// deleted it and the instance really is destroyed.
// ---------------------------------------------------------------------------


// ---------------------------------------------------------------------------
// TRASH
//
// The reconciler deletes files that have no counterpart in Studio's tree. That is correct
// behaviour — but one-way. An edit made on disk while the core was off is seen
// by nobody; when the core starts and writes Studio's tree, that file
// counts as "extra" and disappears, with no way back.
//
// So no managed file is deleted directly; it is moved to the trash.
// The trash is OUTSIDE the sync folder: inside, the watcher would take it for new content
// and the reconciler would delete it on the next pass.
// ---------------------------------------------------------------------------


/// How long a file written by something else is left for the watcher to take in.
const FRESH_FILE: std::time::Duration = std::time::Duration::from_secs(10);

/// A file the core did not write, changed in the last few seconds: a new script the
/// watcher has not taken in yet. Written while Studio sent a batch, it was not in the model
/// when the writer ran and was removed as an extra, so it never reached Studio.
pub(crate) fn is_fresh_from_outside(path: &Path) -> bool {
    let recent = fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < FRESH_FILE);
    recent && fs::read_to_string(path).is_ok_and(|content| !is_own_write(path, &content))
}

/// `allow_removal`: until it is certain that the model reflects Studio's real tree
/// (until a FULL_SYNC has completed in this session) NO file is removed from disk.
/// Otherwise an empty model would mean "everything on disk is extra": opening the
/// editor with Studio closed moved every file in the sync folder to the trash.
pub fn write_full_tree(dm: &DataModel, sync_dir: &str, ignore: &[String], allow_removal: bool) {
    let root = Path::new(sync_dir);
    let _ = fs::create_dir_all(root);

    // 1) Files that should exist
    let mut expected: std::collections::HashMap<PathBuf, String> = std::collections::HashMap::new();
    for (uuid, node) in dm.get_all_instances() {
        if node.class_name == "DataModel" {
            continue;
        }
        if let Some(file) = data_file(dm, sync_dir, uuid) {
            expected.insert(file, node_content(node));
        }
        // Scripts keep their properties/attributes in a separate meta file.
        if let Some(meta) = meta_file(dm, sync_dir, uuid) {
            expected.insert(meta, meta_content(node));
        }
    }

    // 2) Files that exist on disk
    let mut existing = Vec::new();
    collect_files(root, &mut existing);

    // 3) Remove the extras — only when the model is authoritative (see allow_removal).
    let mut removed = 0usize;
    let mut kept = 0usize;
    for path in &existing {
        if expected.contains_key(path) {
            continue;
        }
        // NEVER touch files we do not recognise (README, .gitkeep, personal notes).
        if !is_managed_file(path) {
            continue;
        }
        // Paths the user chose to ignore are protected too.
        if is_ignored(path, sync_dir, ignore) {
            continue;
        }
        if !allow_removal || is_fresh_from_outside(path) {
            kept += 1;
            continue;
        }
        if move_to_trash(path, sync_dir).is_ok() {
            forget_write(path);
            record_delete(path);
            removed += 1;
        }
    }

    // 4) Write what is missing or changed (leave identical files alone)
    let mut written = 0usize;
    let mut rescued: Vec<PathBuf> = Vec::new();
    for (path, content) in &expected {
        let on_disk = fs::read_to_string(path).ok();
        if let Some(current) = on_disk.as_deref() {
            if current == content.as_str() || same_apart_from_timestamp(current, content) {
                continue;
            }
        }
        // A file that differs from the model and does NOT hold the content we last wrote
        // was changed by something else -- almost always an edit made while the core was
        // not running. Studio's version still wins, because Studio is the session's
        // authority, but the edit is copied to the trash first and reported. It used to be
        // overwritten silently: work done with the core down simply disappeared.
        if let Some(current) = &on_disk {
            if !is_own_write(path, current) && copy_to_trash(path, sync_dir).is_ok() {
                rescued.push(path.clone());
            }
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::write(path, content) {
            Ok(_) => {
                record_write(path, content);
                written += 1;
            }
            Err(e) => tracing::error!("layout: could not write file ({:?}): {}", path, e),
        }
    }

    // 5) Clean up folders that became empty
    remove_empty_dirs(root, root);

    if !rescued.is_empty() {
        let shown: Vec<String> = rescued
            .iter()
            .take(10)
            .map(|p| p.display().to_string())
            .collect();
        tracing::warn!(
            "{} file(s) had been changed on disk since the core last wrote them. Studio's              version was written over them; a copy of what was on disk is in {}/{}.
  {}{}",
            rescued.len(),
            trash_root(sync_dir).display(),
            run_label(),
            shown.join("
  "),
            if rescued.len() > shown.len() {
                format!("
  ... and {} more", rescued.len() - shown.len())
            } else {
                String::new()
            }
        );
    }
    if kept > 0 {
        tracing::debug!(
            "layout: {} file(s) not in the model were kept — Studio has not synced yet",
            kept
        );
    }
    if written > 0 || removed > 0 {
        tracing::debug!(
            "layout: synced ({} instances) — {} written, {} removed",
            expected.len(),
            written,
            removed
        );
    }
}

#[cfg(test)]
mod tests;
