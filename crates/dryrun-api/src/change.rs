use crate::path::RelPath;
use crate::tx::TxId;

/// File-level change recorded inside a shadow transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Added { path: RelPath },
    Modified { path: RelPath },
    Deleted { path: RelPath },
    Renamed { from: RelPath, to: RelPath },
}

impl Change {
    /// Returns the primary target path affected by this change.
    #[must_use]
    pub fn path(&self) -> &RelPath {
        match self {
            Self::Added { path } | Self::Modified { path } | Self::Deleted { path } => path,
            Self::Renamed { to, .. } => to,
        }
    }
}

/// Subset of shadow changes approved for commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    All,
    Paths(Vec<RelPath>),
}

impl Selection {
    #[must_use]
    pub fn contains(&self, path: &RelPath) -> bool {
        match self {
            Self::All => true,
            Self::Paths(paths) => paths.iter().any(|candidate| candidate == path),
        }
    }
}

/// Reason a shadow change cannot be applied cleanly to the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictKind {
    ModifiedOnBoth,
    DeletedOnHostModifiedInShadow,
    ModifiedOnHostDeletedInShadow,
    AddedOnBoth,
    TypeMismatch,
}

/// Conflict detected during preflight or commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub path: RelPath,
    pub kind: ConflictKind,
}

/// User decision for resolving a detected conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Resolution {
    KeepMine,
    KeepAgent,
    KeepBoth,
}

/// Outcome of committing a selected subset of changes from a transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitReport {
    pub tx: TxId,
    pub committed: Vec<RelPath>,
    pub skipped: Vec<RelPath>,
    pub conflicts: Vec<Conflict>,
}

#[cfg(test)]
mod tests {
    use super::{Change, CommitReport, Conflict, ConflictKind, Resolution, Selection};
    use crate::path::RelPath;
    use crate::tx::TxId;

    fn rel(raw: &str) -> RelPath {
        RelPath::new(raw).unwrap_or_else(|e| panic!("valid test path `{raw}`: {e}"))
    }

    #[test]
    fn change_returns_target_path() {
        let added = Change::Added {
            path: rel("src/new.rs"),
        };
        let modified = Change::Modified {
            path: rel("src/lib.rs"),
        };
        let deleted = Change::Deleted {
            path: rel("src/old.rs"),
        };
        let renamed = Change::Renamed {
            from: rel("src/a.rs"),
            to: rel("src/b.rs"),
        };

        assert_eq!(added.path().as_str(), "src/new.rs");
        assert_eq!(modified.path().as_str(), "src/lib.rs");
        assert_eq!(deleted.path().as_str(), "src/old.rs");
        assert_eq!(renamed.path().as_str(), "src/b.rs");
    }

    #[test]
    fn selection_matches_all_or_listed_paths() {
        let a = rel("a.txt");
        let b = rel("b.txt");
        assert!(Selection::All.contains(&a));
        assert!(Selection::All.contains(&b));

        let partial = Selection::Paths(vec![a.clone()]);
        assert!(partial.contains(&a));
        assert!(!partial.contains(&b));
    }

    #[test]
    fn commit_report_tracks_committed_skipped_and_conflicts() {
        let report = CommitReport {
            tx: TxId::new(10),
            committed: vec![rel("a.txt")],
            skipped: vec![rel("b.txt")],
            conflicts: vec![Conflict {
                path: rel("c.txt"),
                kind: ConflictKind::ModifiedOnBoth,
            }],
        };

        assert_eq!(report.tx, TxId::new(10));
        assert_eq!(report.committed.len(), 1);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.conflicts.len(), 1);
        assert_ne!(Resolution::KeepMine, Resolution::KeepAgent);
        assert_ne!(Resolution::KeepAgent, Resolution::KeepBoth);
    }
}
