use mn_kicad::{hierarchy, probe, render_doc};
use std::path::Path;

#[test]
fn viewer_navigates_reused_and_nested_sheets() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/kicad/hierarchy");
    let load = |branch: &[&str]| {
        hierarchy::load(
            &root,
            &root.join("design.kicad_sch"),
            &branch.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        )
    };
    let (_, children) = load(&[]).unwrap();
    assert_eq!(
        children.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["Left", "Right"]
    );
    for (branch, reference) in [
        (vec!["left"], "R11"),
        (vec!["right"], "R21"),
        (vec!["left", "filter"], "R31"),
    ] {
        let (doc, _) = load(&branch).unwrap();
        assert_eq!(probe::parts(&doc)[0].reference, reference);
        assert!(probe::bom_csv(&probe::bom(&doc)).contains(reference));
        assert!(render_doc(&doc, &Default::default()).svg.contains("<path"));
    }
    let (_, children) = load(&["left", "filter"]).unwrap();
    assert!(children.iter().all(|s| s.error.is_some()));
    assert!(load(&["left", "filter", "back"]).is_err());
    assert!(load(&["left", "filter", "escape"]).is_err());
}

#[test]
fn revision_branches_follow_each_tree_and_keep_instance_annotations() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/kicad/hierarchy");
    let design = Path::new("design.kicad_sch");
    let load = |branch: &[&str], historical: bool| {
        hierarchy::revision_branch(
            design,
            &branch.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            |p| {
                let text = std::fs::read_to_string(root.join(p)).map_err(|e| e.to_string())?;
                Ok(if historical && p == design {
                    text.replace("(uuid right)", "(uuid retired)")
                } else if historical {
                    text.replace("R11", "R10")
                } else {
                    text
                })
            },
        )
    };
    for (branch, historical, reference) in [
        (vec!["left"], true, "R10"),
        (vec!["left"], false, "R11"),
        (vec!["right"], false, "R21"),
        (vec!["left", "filter"], true, "R31"),
    ] {
        let (doc, _) = load(&branch, historical).unwrap().unwrap();
        assert_eq!(probe::parts(&doc)[0].reference, reference);
    }
    assert!(load(&["right"], true).unwrap().is_none());
    assert!(load(&["retired"], false).unwrap().is_none());
    assert!(load(&["retired"], true).unwrap().is_some());
    assert!(load(&["left", "filter", "back"], true).is_err());
    assert!(load(&["left", "filter", "escape"], false).is_err());
}

#[test]
fn revision_branch_uses_the_parent_from_that_revision() {
    let design = Path::new("board/design.kicad_sch");
    let branch = vec![String::from("channel")];
    for directory in ["before", "after"] {
        let child = format!("board/{directory}/channel.kicad_sch");
        let mut reads = Vec::new();
        let result = hierarchy::revision_branch(design, &branch, |path| {
            reads.push(path.to_owned());
            if path == design {
                Ok(format!(
                    r#"(kicad_sch (sheet (uuid channel) (property "Sheetfile" "{directory}/channel.kicad_sch")))"#
                ))
            } else {
                Err("missing in this tree".into())
            }
        });
        let message = result.err().unwrap();
        assert!(message.contains(&child));
        assert!(message.contains("missing in this tree"));
        assert_eq!(reads, [design.to_owned(), child.into()]);
    }
}

#[test]
fn absent_revision_root_is_distinct_from_a_broken_sheet_link() {
    let root = Path::new("design.kicad_sch");
    let branch = [String::from("left")];
    assert!(hierarchy::revision_side(root, &branch, |_| Ok(None))
        .unwrap()
        .is_none());
    let design = include_str!("../../../tests/fixtures/kicad/hierarchy/design.kicad_sch");
    let result = hierarchy::revision_side(root, &branch, |path| {
        Ok((path == root).then(|| design.to_owned()))
    });
    assert!(result
        .err()
        .unwrap()
        .contains("channels/channel.kicad_sch: File missing"));
    let unreadable = hierarchy::revision_side(root, &branch, |_| Err("unreadable".into()));
    assert!(unreadable.err().unwrap().contains("unreadable"));
}
