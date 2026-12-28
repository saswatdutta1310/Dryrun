use dryrun_api::{TxId, TxState};

/// Event kind recorded whenever a transaction changes state.
pub const EVENT_KIND_STATE_TRANSITION: &str = "state_transition";

/// Persisted audit event associated with a transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxEvent {
    pub id: u64,
    pub tx_id: TxId,
    pub kind: String,
    pub from_state: Option<TxState>,
    pub to_state: Option<TxState>,
    pub detail: Option<String>,
    pub created_at: i64,
}
