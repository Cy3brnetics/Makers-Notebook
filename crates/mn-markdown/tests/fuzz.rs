//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


const MD: &str = "# Project\n\n## Todo\n- [ ] Order parts 📅 2026-11-20 #bench\n- [x] Draw schematic\n  - [ ] nested\n\n## Doing\n- Card with [[Wiki Link|alias]] and [md](notes/a.md)\n\n## Done\n1. numbered\n\n```\n## not a heading\n```\n\n> quote\n| a | b |\n|---|---|\n";
const DICT: &[&str] = &["# ", "## ", "- [ ] ", "- [x] ", "  ", "\t", "```", "[[", "]]", "](", "📅 ", "⏫", "\n", "\r\n", "<!--", "-->", "---\n"];

#[test]
fn fuzz_markdown_views() {
    Fuzz::new("markdown").seed(MD).dict(DICT).run_str(|t| {
        let _ = mn_markdown::kanban::parse(t);
        let _ = mn_markdown::outline::parse(t);
        let _ = mn_markdown::tasks::extract(t);
        let _ = mn_markdown::links::links(t);
    });
}

#[test]
fn fuzz_markdown_edits() {
    // Edits with arbitrary (often out-of-range) indices must error, not panic.
    Fuzz::new("markdown_edits").seed(MD).dict(DICT).run(|b| {
        let t = String::from_utf8_lossy(b);
        let n = b.first().copied().unwrap_or(0) as usize;
        let m = b.last().copied().unwrap_or(0) as usize;
        let _ = mn_markdown::kanban::move_card(&t, n % 5, m % 7, m % 5, n % 7);
        let _ = mn_markdown::kanban::delete_card(&t, n % 4, m % 9);
        let _ = mn_markdown::kanban::move_column(&t, n % 4, m % 4);
        let _ = mn_markdown::kanban::edit_card(&t, n % 4, m % 4, "x\n## y");
        let _ = mn_markdown::outline::move_node(&t, n % 30, Some(m % 30), n % 3);
        let _ = mn_markdown::outline::delete(&t, m % 30);
        let _ = mn_markdown::outline::rename(&t, n % 30, "z");
        let _ = mn_markdown::set_checked(&t, n % 30, m.is_multiple_of(2));
        let _ = mn_markdown::tasks::meta(&t);
    });
}
