//! A data file whose only difference from the model is `last_updated`.

use crate::layout::*;
use crate::model::{DataModel, InstanceNode};
use std::fs;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("syncix-timestamp-{}", name));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src")).unwrap();
    root
}

fn model_with(node: &InstanceNode) -> DataModel {
    let mut dm = DataModel::new();
    dm.upsert_instance(node.clone()).unwrap();
    dm
}

fn box_part() -> InstanceNode {
    let mut node = InstanceNode::new("Part", "Box");
    node.parent = None;
    node.last_updated = 1_000;
    node
}

/// The incident: every FULL_SYNC stamps the model anew, so every data file was written
/// again with nothing changed but the time, and git showed the whole tree as modified.
#[test]
fn a_new_timestamp_alone_does_not_rewrite_the_file() {
    let root = scratch("unchanged");
    let sync = root.join("src");
    let s = sync.to_str().unwrap();
    let mut node = box_part();

    write_full_tree(&model_with(&node), s, &[], true);
    let file = sync.join("Box.part.json");
    let first = fs::read_to_string(&file).unwrap();

    node.last_updated = 2_000;
    write_full_tree(&model_with(&node), s, &[], true);

    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        first,
        "only the time changed, so the file stays as it was"
    );
}

/// A core that has just started has no record of its own writes, so a file that differed
/// only in its time was taken for an offline edit and copied to the trash.
#[test]
fn a_fresh_core_does_not_take_an_old_timestamp_for_an_offline_edit() {
    let root = scratch("fresh-core");
    let sync = root.join("src");
    let s = sync.to_str().unwrap();
    let mut node = box_part();

    write_full_tree(&model_with(&node), s, &[], true);
    forget_write(&sync.join("Box.part.json"));

    node.last_updated = 2_000;
    write_full_tree(&model_with(&node), s, &[], true);

    assert!(
        trash_entries(s).is_empty(),
        "nothing was edited, so nothing belongs in the trash"
    );
}

#[test]
fn a_real_change_is_still_written() {
    let root = scratch("changed");
    let sync = root.join("src");
    let s = sync.to_str().unwrap();
    let mut node = box_part();

    write_full_tree(&model_with(&node), s, &[], true);

    node.last_updated = 2_000;
    node.tags = vec!["Glowing".to_string()];
    write_full_tree(&model_with(&node), s, &[], true);

    let written = fs::read_to_string(sync.join("Box.part.json")).unwrap();
    assert!(written.contains("Glowing"), "{}", written);
    assert!(written.contains("2000"), "a written file carries the model's time: {}", written);
}

#[test]
fn comparison_ignores_only_the_timestamp() {
    let a = r#"{"name": "Box", "last_updated": 1}"#;
    assert!(same_apart_from_timestamp(a, r#"{"name": "Box", "last_updated": 2}"#));
    assert!(!same_apart_from_timestamp(a, r#"{"name": "Crate", "last_updated": 1}"#));
    assert!(!same_apart_from_timestamp(a, "print('not json')"));
    assert!(!same_apart_from_timestamp(r#"{"name": "Box"}"#, r#"{"name": "Box"}"#));
}
