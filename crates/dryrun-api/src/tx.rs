use std::fmt;

/// Unique identifier for a dryrun transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TxId(u64);

impl TxId {
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for TxId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tx-{}", self.0)
    }
}

/// Unique identifier for a checkpoint within a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CheckpointId(u64);

impl CheckpointId {
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for CheckpointId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cp-{}", self.0)
    }
}

/// Lifecycle state of a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TxState {
    Begin,
    Running,
    Preview,
    Preflight,
    Committing,
    Committed,
    RolledBack,
    Conflict,
}

impl TxState {
    /// Terminal states cannot transition further.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Committed | Self::RolledBack)
    }
}

impl fmt::Display for TxState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Begin => "BEGIN",
            Self::Running => "RUNNING",
            Self::Preview => "PREVIEW",
            Self::Preflight => "PREFLIGHT",
            Self::Committing => "COMMITTING",
            Self::Committed => "COMMITTED",
            Self::RolledBack => "ROLLED_BACK",
            Self::Conflict => "CONFLICT",
        };
        f.write_str(label)
    }
}

/// Snapshot of a transaction's current state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxStatus {
    pub id: TxId,
    pub state: TxState,
    pub checkpoint: Option<CheckpointId>,
}

#[cfg(test)]
mod tests {
    use super::{CheckpointId, TxId, TxState, TxStatus};

    #[test]
    fn identifiers_format_and_round_trip() {
        let tx = TxId::new(42);
        let cp = CheckpointId::new(7);
        assert_eq!(tx.as_u64(), 42);
        assert_eq!(cp.as_u64(), 7);
        assert_eq!(tx.to_string(), "tx-42");
        assert_eq!(cp.to_string(), "cp-7");
    }

    #[test]
    fn state_display_and_terminal_flags() {
        let cases = [
            (TxState::Begin, "BEGIN", false),
            (TxState::Running, "RUNNING", false),
            (TxState::Preview, "PREVIEW", false),
            (TxState::Preflight, "PREFLIGHT", false),
            (TxState::Committing, "COMMITTING", false),
            (TxState::Committed, "COMMITTED", true),
            (TxState::RolledBack, "ROLLED_BACK", true),
            (TxState::Conflict, "CONFLICT", false),
        ];

        for (state, expected, terminal) in cases {
            assert_eq!(state.to_string(), expected);
            assert_eq!(state.is_terminal(), terminal);
        }
    }

    #[test]
    fn status_holds_state_and_checkpoint() {
        let status = TxStatus {
            id: TxId::new(1),
            state: TxState::Preview,
            checkpoint: Some(CheckpointId::new(2)),
        };
        assert_eq!(status.id, TxId::new(1));
        assert_eq!(status.state, TxState::Preview);
        assert_eq!(status.checkpoint, Some(CheckpointId::new(2)));
    }
}
