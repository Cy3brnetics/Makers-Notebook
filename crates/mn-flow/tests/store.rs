//! Acceptance: declarative storage under `flows/` (git-friendly), run
//! records under `.maker/flows/runs/`.

use mn_flow::{store, Capability, Flow};

#[test]
fn flows_live_in_the_flows_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let f = Flow::new("Find one small thing & fix it!");
    let path = store::save_flow(root, &f).unwrap();
    assert_eq!(path, "flows/find-one-small-thing-fix-it.flow.json");
    assert!(root.join(&path).is_file());
    let back = store::load_flow(root, &path).unwrap();
    assert_eq!(back, f);
    let list = store::list_flows(root).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].path.as_str(), list[0].name.as_str()), (path.as_str(), "Find one small thing & fix it!"));
    assert_eq!(list[0].id, f.id);
    // names must stay inside flows/
    assert!(store::load_flow(root, "../secrets.flow.json").is_err());
    assert!(store::load_flow(root, "flows/x.json").is_err(), "only .flow.json files");
    store::delete_flow(root, &path).unwrap();
    assert!(store::list_flows(root).unwrap().is_empty());
}

#[test]
fn saving_from_the_editor_never_changes_grants() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut f = Flow::new("guarded");
    let path = store::save_flow(root, &f).unwrap();
    // the user grants through the dedicated path
    store::set_capabilities(root, &path, [Capability::AiLocal].into_iter().collect()).unwrap();
    assert!(store::load_flow(root, &path).unwrap().capabilities.contains(&Capability::AiLocal));
    // an editor save (or anything else calling save_flow_at) carrying extra grants keeps the file's
    f.capabilities.insert(Capability::Tools("project_write".into()));
    f.capabilities.insert(Capability::Triggers);
    store::save_flow_at(root, &path, &f).unwrap();
    let back = store::load_flow(root, &path).unwrap();
    assert_eq!(back.capabilities, [Capability::AiLocal].into_iter().collect(), "grants change only through set_capabilities");
    // a brand-new file saved with grants gets none
    let mut g = Flow::new("fresh");
    g.capabilities.insert(Capability::AiPaid);
    let p = store::save_flow(root, &g).unwrap();
    assert!(store::load_flow(root, &p).unwrap().capabilities.is_empty());
}

#[test]
fn names_that_collide_get_a_suffix() {
    let dir = tempfile::tempdir().unwrap();
    let a = store::save_flow(dir.path(), &Flow::new("Same")).unwrap();
    let b = store::save_flow(dir.path(), &Flow::new("Same")).unwrap();
    assert_eq!(a, "flows/same.flow.json");
    assert_eq!(b, "flows/same-2.flow.json");
    // saving the same flow again keeps its file
    let f = store::load_flow(dir.path(), &a).unwrap();
    assert_eq!(store::save_flow(dir.path(), &f).unwrap(), a);
}

#[test]
fn slugs_are_safe() {
    assert_eq!(store::slug("  Nightly: sweep → cleanup  "), "nightly-sweep-cleanup");
    assert_eq!(store::slug("../../etc"), "etc");
    assert_eq!(store::slug("***"), "flow");
}
