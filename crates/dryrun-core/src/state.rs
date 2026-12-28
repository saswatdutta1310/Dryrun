use dryrun_api::{Error, TxId, TxState};

/// All lifecycle states in [`TxState`].
pub const ALL_STATES: [TxState; 8] = [
    TxState::Begin,
    TxState::Running,
    TxState::Preview,
    TxState::Preflight,
    TxState::Committing,
    TxState::Committed,
    TxState::RolledBack,
    TxState::Conflict,
];

/// Returns `true` if transitioning from `from` to `to` is permitted.
#[must_use]
pub const fn is_transition_allowed(from: TxState, to: TxState) -> bool {
    matches!(
        (from, to),
        (TxState::Begin, TxState::Running | TxState::RolledBack)
            | (
                TxState::Running,
                TxState::Preview | TxState::Preflight | TxState::RolledBack
            )
            | (
                TxState::Preview,
                TxState::Running | TxState::Preflight | TxState::RolledBack
            )
            | (
                TxState::Preflight,
                TxState::Committing | TxState::Conflict | TxState::Running | TxState::RolledBack
            )
            | (
                TxState::Committing,
                TxState::Committed | TxState::Conflict | TxState::RolledBack
            )
            | (
                TxState::Conflict,
                TxState::Preflight | TxState::Running | TxState::RolledBack
            )
    )
}

/// Validates a transaction state transition in one place.
pub fn validate_transition(id: TxId, from: TxState, to: TxState) -> Result<(), Error> {
    if is_transition_allowed(from, to) {
        return Ok(());
    }

    Err(Error::InvalidState {
        id,
        state: from,
        expected: expected_source_states(to),
    })
}

const fn expected_source_states(to: TxState) -> &'static str {
    match to {
        TxState::Begin => "none (initial state)",
        TxState::Running => "BEGIN, PREVIEW, PREFLIGHT, or CONFLICT",
        TxState::Preview => "RUNNING",
        TxState::Preflight => "RUNNING, PREVIEW, or CONFLICT",
        TxState::Committing => "PREFLIGHT",
        TxState::Committed => "COMMITTING",
        TxState::RolledBack => "non-terminal state",
        TxState::Conflict => "PREFLIGHT or COMMITTING",
    }
}

#[cfg(test)]
mod tests {
    use super::{ALL_STATES, is_transition_allowed, validate_transition};
    use dryrun_api::{Error, TxId, TxState};

    fn expected_allowed(from: TxState, to: TxState) -> bool {
        match from {
            TxState::Begin => matches!(to, TxState::Running | TxState::RolledBack),
            TxState::Running => {
                matches!(
                    to,
                    TxState::Preview | TxState::Preflight | TxState::RolledBack
                )
            }
            TxState::Preview => {
                matches!(
                    to,
                    TxState::Running | TxState::Preflight | TxState::RolledBack
                )
            }
            TxState::Preflight => matches!(
                to,
                TxState::Committing | TxState::Conflict | TxState::Running | TxState::RolledBack
            ),
            TxState::Committing => {
                matches!(
                    to,
                    TxState::Committed | TxState::Conflict | TxState::RolledBack
                )
            }
            TxState::Conflict => {
                matches!(
                    to,
                    TxState::Preflight | TxState::Running | TxState::RolledBack
                )
            }
            TxState::Committed | TxState::RolledBack => false,
        }
    }

    #[test]
    fn validates_every_allowed_and_refused_transition() {
        let tx = TxId::new(1);
        let mut allowed_count = 0usize;
        let mut refused_count = 0usize;

        for from in ALL_STATES {
            for to in ALL_STATES {
                let allowed = expected_allowed(from, to);
                assert_eq!(
                    is_transition_allowed(from, to),
                    allowed,
                    "mismatch for {from} -> {to}"
                );

                let result = validate_transition(tx, from, to);
                if allowed {
                    allowed_count += 1;
                    assert_eq!(result, Ok(()), "expected {from} -> {to} to succeed");
                } else {
                    refused_count += 1;
                    assert!(
                        matches!(
                            result,
                            Err(Error::InvalidState {
                                id,
                                state,
                                ..
                            }) if id == tx && state == from
                        ),
                        "expected InvalidState for {from} -> {to}, got {result:?}"
                    );
                }
            }
        }

        assert_eq!(allowed_count + refused_count, 64);
        assert_eq!(allowed_count, 18);
        assert_eq!(refused_count, 46);
    }
}
