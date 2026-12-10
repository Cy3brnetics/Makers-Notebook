//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_unified_diff() {
    let d = "diff --git a/src/main.rs b/src/main.rs\nindex 1111111..2222222 100644\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,3 +1,4 @@\n fn main() {\n-    old();\n+    new();\n+    more();\n }\n@@ -10 +11,0 @@\n-gone\n\\ No newline at end of file\ndiff --git a/img.png b/img.png\nBinary files a/img.png and b/img.png differ\n";
    Fuzz::new("diff").seed(d).dict(["@@ -", " +", " @@", "@@ -4294967295,4294967295 +0,0 @@", "--- ", "+++ ", "diff --git ", "\n+", "\n-", "\n ", "\\ No newline"]).run_str(|t| {
        let _ = mn_vcs::diff::parse(t);
    });
}
