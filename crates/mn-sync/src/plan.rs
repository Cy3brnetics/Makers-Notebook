//! The three-way decision per path (ADR 0017 decision 7).

use serde::Serialize;

/// L = local hash, B = base (last agreed) hash, R = remote hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Action {
    /// Both sides agree (possibly both deleted): record it as the base.
    Adopt,
    /// Remote changed, local didn't.
    Download,
    /// Remote deleted, local unchanged: move the local file to the trash.
    TrashLocal,
    /// Local changed, remote didn't (or the edit beats a remote delete).
    Upload,
    /// Local deleted, remote unchanged.
    DeleteRemote,
    /// Both edited: try a three-way merge, otherwise keep both.
    Merge,
}

pub fn decide(l: Option<&str>, b: Option<&str>, r: Option<&str>) -> Action {
    if l == r {
        return Action::Adopt;
    }
    if l == b {
        return if r.is_none() { Action::TrashLocal } else { Action::Download };
    }
    if r == b {
        return if l.is_none() { Action::DeleteRemote } else { Action::Upload };
    }
    match (l, r) {
        (None, Some(_)) => Action::Download, // edit (remote) beats delete (local)
        (Some(_), None) => Action::Upload,   // edit (local) beats delete (remote)
        _ => Action::Merge,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    #[test]
    fn table() {
        let (a, b, c) = (Some("a"), Some("b"), Some("c"));
        // l, base, r
        assert_eq!(decide(a, a, a), Adopt);
        assert_eq!(decide(None, a, None), Adopt); // both deleted
        assert_eq!(decide(b, a, b), Adopt); // same edit on both sides
        assert_eq!(decide(a, None, a), Adopt); // same new file on both
        assert_eq!(decide(a, a, b), Download);
        assert_eq!(decide(None, None, a), Download); // new remote file
        assert_eq!(decide(a, a, None), TrashLocal);
        assert_eq!(decide(b, a, a), Upload);
        assert_eq!(decide(a, None, None), Upload); // new local file
        assert_eq!(decide(None, a, a), DeleteRemote);
        assert_eq!(decide(None, a, b), Download); // remote edit beats local delete
        assert_eq!(decide(b, a, None), Upload); // local edit beats remote delete
        assert_eq!(decide(b, a, c), Merge);
        assert_eq!(decide(b, None, c), Merge); // both created different files
    }
}
