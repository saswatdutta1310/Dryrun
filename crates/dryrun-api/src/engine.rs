use crate::change::{Change, CommitReport, Resolution, Selection};
use crate::error::Error;
use crate::path::RelPath;
use crate::tx::{CheckpointId, TxId, TxState, TxStatus};

/// Which view of a file to read within a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadView {
    Original,
    Shadow,
}

/// Summary entry for a past or active transaction in engine history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxRecord {
    pub id: TxId,
    pub state: TxState,
    pub summary: Option<String>,
}

/// Contract between the dryrun shadow engine and every user interface.
///
/// Implementations manage isolated shadow workspaces without exposing I/O
/// details in the API surface.
pub trait ShadowEngine {
    fn begin(&mut self) -> Result<TxId, Error>;

    fn status(&self, tx: TxId) -> Result<TxStatus, Error>;

    fn list(&self, tx: TxId) -> Result<Vec<RelPath>, Error>;

    fn read(&self, tx: TxId, path: &RelPath, view: ReadView) -> Result<Vec<u8>, Error>;

    fn write(&mut self, tx: TxId, path: &RelPath, contents: &[u8]) -> Result<(), Error>;

    fn delete(&mut self, tx: TxId, path: &RelPath) -> Result<(), Error>;

    fn rename(&mut self, tx: TxId, from: &RelPath, to: &RelPath) -> Result<(), Error>;

    fn checkpoint(&mut self, tx: TxId) -> Result<CheckpointId, Error>;

    fn rewind(&mut self, tx: TxId, checkpoint: CheckpointId) -> Result<(), Error>;

    fn changes(&self, tx: TxId) -> Result<Vec<Change>, Error>;

    fn commit(&mut self, tx: TxId, selection: &Selection) -> Result<CommitReport, Error>;

    fn resolve(&mut self, tx: TxId, path: &RelPath, resolution: Resolution) -> Result<(), Error>;

    fn rollback(&mut self, tx: TxId) -> Result<(), Error>;

    /// Creates a new transaction containing the inverse of `tx` so the user
    /// can review and approve the undo before it modifies the workspace.
    fn undo(&mut self, tx: TxId) -> Result<TxId, Error>;

    fn history(&self) -> Result<Vec<TxRecord>, Error>;
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{ReadView, ShadowEngine, TxRecord};
    use crate::change::{Change, CommitReport, Resolution, Selection};
    use crate::error::Error;
    use crate::path::RelPath;
    use crate::tx::{CheckpointId, TxId, TxState, TxStatus};

    #[derive(Default)]
    struct MockEngine {
        next_tx: u64,
        next_cp: u64,
        txs: BTreeMap<TxId, TxState>,
        files: BTreeMap<RelPath, Vec<u8>>,
    }

    impl ShadowEngine for MockEngine {
        fn begin(&mut self) -> Result<TxId, Error> {
            self.next_tx += 1;
            let id = TxId::new(self.next_tx);
            self.txs.insert(id, TxState::Running);
            Ok(id)
        }

        fn status(&self, tx: TxId) -> Result<TxStatus, Error> {
            let state = self.txs.get(&tx).copied().ok_or(Error::TxNotFound(tx))?;
            Ok(TxStatus {
                id: tx,
                state,
                checkpoint: None,
            })
        }

        fn list(&self, tx: TxId) -> Result<Vec<RelPath>, Error> {
            self.status(tx)?;
            Ok(self.files.keys().cloned().collect())
        }

        fn read(&self, tx: TxId, path: &RelPath, _view: ReadView) -> Result<Vec<u8>, Error> {
            self.status(tx)?;
            self.files
                .get(path)
                .cloned()
                .ok_or_else(|| Error::PathNotFound { path: path.clone() })
        }

        fn write(&mut self, tx: TxId, path: &RelPath, contents: &[u8]) -> Result<(), Error> {
            self.status(tx)?;
            self.files.insert(path.clone(), contents.to_vec());
            Ok(())
        }

        fn delete(&mut self, tx: TxId, path: &RelPath) -> Result<(), Error> {
            self.status(tx)?;
            self.files
                .remove(path)
                .ok_or_else(|| Error::PathNotFound { path: path.clone() })?;
            Ok(())
        }

        fn rename(&mut self, tx: TxId, from: &RelPath, to: &RelPath) -> Result<(), Error> {
            self.status(tx)?;
            let data = self
                .files
                .remove(from)
                .ok_or_else(|| Error::PathNotFound { path: from.clone() })?;
            self.files.insert(to.clone(), data);
            Ok(())
        }

        fn checkpoint(&mut self, tx: TxId) -> Result<CheckpointId, Error> {
            self.status(tx)?;
            self.next_cp += 1;
            Ok(CheckpointId::new(self.next_cp))
        }

        fn rewind(&mut self, tx: TxId, _checkpoint: CheckpointId) -> Result<(), Error> {
            self.status(tx)?;
            Ok(())
        }

        fn changes(&self, tx: TxId) -> Result<Vec<Change>, Error> {
            self.status(tx)?;
            Ok(self
                .files
                .keys()
                .cloned()
                .map(|path| Change::Modified { path })
                .collect())
        }

        fn commit(&mut self, tx: TxId, _selection: &Selection) -> Result<CommitReport, Error> {
            self.status(tx)?;
            self.txs.insert(tx, TxState::Committed);
            Ok(CommitReport {
                tx,
                committed: self.files.keys().cloned().collect(),
                skipped: Vec::new(),
                conflicts: Vec::new(),
            })
        }

        fn resolve(
            &mut self,
            tx: TxId,
            _path: &RelPath,
            _resolution: Resolution,
        ) -> Result<(), Error> {
            self.status(tx)?;
            Ok(())
        }

        fn rollback(&mut self, tx: TxId) -> Result<(), Error> {
            self.status(tx)?;
            self.txs.insert(tx, TxState::RolledBack);
            Ok(())
        }

        fn undo(&mut self, tx: TxId) -> Result<TxId, Error> {
            self.status(tx)?;
            self.begin()
        }

        fn history(&self) -> Result<Vec<TxRecord>, Error> {
            Ok(self
                .txs
                .iter()
                .map(|(&id, &state)| TxRecord {
                    id,
                    state,
                    summary: None,
                })
                .collect())
        }
    }

    #[test]
    fn trait_is_object_safe_and_undo_creates_new_tx() {
        let mut engine = MockEngine::default();
        let dyn_engine: &mut dyn ShadowEngine = &mut engine;

        let tx1 = dyn_engine
            .begin()
            .unwrap_or_else(|e| panic!("begin failed: {e}"));
        let path = RelPath::new("src/lib.rs").unwrap_or_else(|e| panic!("valid path: {e}"));
        assert!(dyn_engine.write(tx1, &path, b"hello").is_ok());
        assert_eq!(
            dyn_engine.read(tx1, &path, ReadView::Shadow),
            Ok(b"hello".to_vec())
        );

        let report = dyn_engine
            .commit(tx1, &Selection::All)
            .unwrap_or_else(|e| panic!("commit failed: {e}"));
        assert_eq!(report.committed, vec![path]);

        let undo_tx = dyn_engine
            .undo(tx1)
            .unwrap_or_else(|e| panic!("undo failed: {e}"));
        assert_ne!(undo_tx, tx1);
        assert_eq!(
            dyn_engine.status(undo_tx).map(|s| s.state),
            Ok(TxState::Preview.is_terminal()).map(|_| TxState::Running)
        );
        assert_eq!(dyn_engine.history().map(|h| h.len()), Ok(2));
    }
}
