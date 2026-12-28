use std::fmt;

use crate::path::RelPath;
use crate::tx::{CheckpointId, TxId, TxState};

/// Reason a candidate relative path failed validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathErrorReason {
    Empty,
    Absolute,
    Backslash,
    ParentTraversal,
    CurrentDirSegment,
    EmptySegment,
    NulByte,
}

impl fmt::Display for PathErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Empty => "path is empty",
            Self::Absolute => "absolute paths are not allowed",
            Self::Backslash => "backslashes are not allowed; use forward slashes",
            Self::ParentTraversal => "parent traversal (..) is not allowed",
            Self::CurrentDirSegment => "current-dir (.) segments are not allowed",
            Self::EmptySegment => "empty path segments are not allowed",
            Self::NulByte => "NUL bytes are not allowed",
        };
        f.write_str(msg)
    }
}

/// Typed error returned by the dryrun API and engine implementations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidPath {
        path: String,
        reason: PathErrorReason,
    },
    PathNotFound {
        path: RelPath,
    },
    Conflict {
        path: RelPath,
    },
    TxNotFound(TxId),
    CheckpointNotFound {
        tx: TxId,
        checkpoint: CheckpointId,
    },
    InvalidState {
        id: TxId,
        state: TxState,
        expected: &'static str,
    },
    Engine {
        path: Option<RelPath>,
        message: String,
    },
}

impl Error {
    /// Returns the offending path when the error is associated with one.
    #[must_use]
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::InvalidPath { path, .. } => Some(path.as_str()),
            Self::PathNotFound { path } | Self::Conflict { path } => Some(path.as_str()),
            Self::Engine { path, .. } => path.as_deref(),
            Self::TxNotFound(_) | Self::CheckpointNotFound { .. } | Self::InvalidState { .. } => {
                None
            }
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath { path, reason } => {
                write!(f, "invalid path `{path}`: {reason}")
            }
            Self::PathNotFound { path } => {
                write!(f, "path not found: `{path}`")
            }
            Self::Conflict { path } => {
                write!(f, "conflict at path `{path}`")
            }
            Self::TxNotFound(id) => {
                write!(f, "transaction not found: {id}")
            }
            Self::CheckpointNotFound { tx, checkpoint } => {
                write!(f, "checkpoint {checkpoint} not found in {tx}")
            }
            Self::InvalidState {
                id,
                state,
                expected,
            } => {
                write!(f, "{id} is in state {state}, expected {expected}")
            }
            Self::Engine {
                path: Some(path),
                message,
            } => {
                write!(f, "engine error at `{path}`: {message}")
            }
            Self::Engine {
                path: None,
                message,
            } => {
                write!(f, "engine error: {message}")
            }
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::{Error, PathErrorReason};
    use crate::path::RelPath;
    use crate::tx::{CheckpointId, TxId, TxState};

    #[test]
    fn error_names_offending_path() {
        let err = Error::InvalidPath {
            path: "../secret".to_owned(),
            reason: PathErrorReason::ParentTraversal,
        };
        assert_eq!(err.path(), Some("../secret"));
        assert!(err.to_string().contains("../secret"));

        let rel = RelPath::new("src/main.rs").unwrap_or_else(|e| panic!("valid path: {e}"));
        let not_found = Error::PathNotFound { path: rel.clone() };
        assert_eq!(not_found.path(), Some("src/main.rs"));
        assert!(not_found.to_string().contains("src/main.rs"));

        let conflict = Error::Conflict { path: rel };
        assert_eq!(conflict.path(), Some("src/main.rs"));
        assert!(conflict.to_string().contains("src/main.rs"));
    }

    #[test]
    fn non_path_errors_format_cleanly() {
        let err = Error::InvalidState {
            id: TxId::new(3),
            state: TxState::Committed,
            expected: "RUNNING",
        };
        assert_eq!(err.path(), None);
        assert!(err.to_string().contains("tx-3"));
        assert!(err.to_string().contains("COMMITTED"));

        let cp_err = Error::CheckpointNotFound {
            tx: TxId::new(3),
            checkpoint: CheckpointId::new(9),
        };
        assert_eq!(cp_err.path(), None);
        assert!(cp_err.to_string().contains("cp-9"));
    }
}
