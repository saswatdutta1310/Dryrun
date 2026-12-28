//! In-memory [`ShadowEngine`] fake for CLI execution and testing.

use std::collections::{BTreeMap, BTreeSet};

use dryrun_api::{
    Change, CheckpointId, CommitReport, Conflict, ConflictKind, Error, ReadView, RelPath,
    Resolution, Selection, ShadowEngine, TxId, TxRecord, TxState, TxStatus,
};

#[derive(Debug, Clone)]
struct TxWorkspace {
    state: TxState,
    base_files: BTreeMap<RelPath, Vec<u8>>,
    shadow_files: BTreeMap<RelPath, Vec<u8>>,
    checkpoints: BTreeMap<CheckpointId, BTreeMap<RelPath, Vec<u8>>>,
    latest_checkpoint: Option<CheckpointId>,
    renames: Vec<(RelPath, RelPath)>,
    conflicts: BTreeSet<RelPath>,
    summary: Option<String>,
}

/// Deterministic in-memory implementation of [`ShadowEngine`].
#[derive(Debug, Default)]
pub struct InMemoryEngine {
    next_tx: u64,
    next_cp: u64,
    host_files: BTreeMap<RelPath, Vec<u8>>,
    txs: BTreeMap<TxId, TxWorkspace>,
}

impl InMemoryEngine {
    /// Creates an empty in-memory engine.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an engine pre-populated with host files.
    #[must_use]
    pub fn with_files(files: BTreeMap<RelPath, Vec<u8>>) -> Self {
        Self {
            host_files: files,
            ..Self::default()
        }
    }

    /// Injects a conflict on `path` inside `tx` for testing `resolve` and `commit`.
    pub fn inject_conflict(&mut self, tx: TxId, path: RelPath) -> Result<(), Error> {
        let ws = self.txs.get_mut(&tx).ok_or(Error::TxNotFound(tx))?;
        ws.conflicts.insert(path);
        ws.state = TxState::Conflict;
        Ok(())
    }

    /// Returns a read-only view of the current committed host files.
    #[must_use]
    pub fn host_files(&self) -> &BTreeMap<RelPath, Vec<u8>> {
        &self.host_files
    }

    fn require_writable_mut(&mut self, tx: TxId) -> Result<&mut TxWorkspace, Error> {
        let ws = self.txs.get_mut(&tx).ok_or(Error::TxNotFound(tx))?;
        if ws.state.is_terminal() {
            return Err(Error::InvalidState {
                id: tx,
                state: ws.state,
                expected: "RUNNING or PREVIEW",
            });
        }
        Ok(ws)
    }
}

impl ShadowEngine for InMemoryEngine {
    fn begin(&mut self) -> Result<TxId, Error> {
        self.next_tx += 1;
        let id = TxId::new(self.next_tx);
        self.txs.insert(
            id,
            TxWorkspace {
                state: TxState::Running,
                base_files: self.host_files.clone(),
                shadow_files: self.host_files.clone(),
                checkpoints: BTreeMap::new(),
                latest_checkpoint: None,
                renames: Vec::new(),
                conflicts: BTreeSet::new(),
                summary: None,
            },
        );
        Ok(id)
    }

    fn status(&self, tx: TxId) -> Result<TxStatus, Error> {
        let ws = self.txs.get(&tx).ok_or(Error::TxNotFound(tx))?;
        Ok(TxStatus {
            id: tx,
            state: ws.state,
            checkpoint: ws.latest_checkpoint,
        })
    }

    fn list(&self, tx: TxId) -> Result<Vec<RelPath>, Error> {
        let ws = self.txs.get(&tx).ok_or(Error::TxNotFound(tx))?;
        Ok(ws.shadow_files.keys().cloned().collect())
    }

    fn read(&self, tx: TxId, path: &RelPath, view: ReadView) -> Result<Vec<u8>, Error> {
        let ws = self.txs.get(&tx).ok_or(Error::TxNotFound(tx))?;
        let map = match view {
            ReadView::Original => &ws.base_files,
            ReadView::Shadow => &ws.shadow_files,
        };
        map.get(path)
            .cloned()
            .ok_or_else(|| Error::PathNotFound { path: path.clone() })
    }

    fn write(&mut self, tx: TxId, path: &RelPath, contents: &[u8]) -> Result<(), Error> {
        let ws = self.require_writable_mut(tx)?;
        ws.shadow_files.insert(path.clone(), contents.to_vec());
        Ok(())
    }

    fn delete(&mut self, tx: TxId, path: &RelPath) -> Result<(), Error> {
        let ws = self.require_writable_mut(tx)?;
        if ws.shadow_files.remove(path).is_none() {
            return Err(Error::PathNotFound { path: path.clone() });
        }
        Ok(())
    }

    fn rename(&mut self, tx: TxId, from: &RelPath, to: &RelPath) -> Result<(), Error> {
        let ws = self.require_writable_mut(tx)?;
        let data = ws
            .shadow_files
            .remove(from)
            .ok_or_else(|| Error::PathNotFound { path: from.clone() })?;
        ws.shadow_files.insert(to.clone(), data);
        ws.renames.push((from.clone(), to.clone()));
        Ok(())
    }

    fn checkpoint(&mut self, tx: TxId) -> Result<CheckpointId, Error> {
        let next_cp = self.next_cp + 1;
        let cp = CheckpointId::new(next_cp);
        {
            let ws = self.require_writable_mut(tx)?;
            ws.checkpoints.insert(cp, ws.shadow_files.clone());
            ws.latest_checkpoint = Some(cp);
        }
        self.next_cp = next_cp;
        Ok(cp)
    }

    fn rewind(&mut self, tx: TxId, checkpoint: CheckpointId) -> Result<(), Error> {
        let ws = self.require_writable_mut(tx)?;
        let snapshot = ws
            .checkpoints
            .get(&checkpoint)
            .cloned()
            .ok_or(Error::CheckpointNotFound { tx, checkpoint })?;
        ws.shadow_files = snapshot;
        Ok(())
    }

    fn changes(&self, tx: TxId) -> Result<Vec<Change>, Error> {
        let ws = self.txs.get(&tx).ok_or(Error::TxNotFound(tx))?;
        let mut out = Vec::new();
        let mut handled_old = BTreeSet::new();
        let mut handled_new = BTreeSet::new();

        for (from, to) in &ws.renames {
            if ws.base_files.contains_key(from)
                && !ws.shadow_files.contains_key(from)
                && ws.shadow_files.contains_key(to)
            {
                handled_old.insert(from.clone());
                handled_new.insert(to.clone());
                out.push(Change::Renamed {
                    from: from.clone(),
                    to: to.clone(),
                });
            }
        }

        for (path, old_bytes) in &ws.base_files {
            if handled_old.contains(path) {
                continue;
            }
            match ws.shadow_files.get(path) {
                Some(new_bytes) if new_bytes != old_bytes => {
                    out.push(Change::Modified { path: path.clone() });
                }
                Some(_) => {}
                None => out.push(Change::Deleted { path: path.clone() }),
            }
        }

        for path in ws.shadow_files.keys() {
            if !handled_new.contains(path) && !ws.base_files.contains_key(path) {
                out.push(Change::Added { path: path.clone() });
            }
        }

        out.sort_by(|a, b| a.path().cmp(b.path()));
        Ok(out)
    }

    fn commit(&mut self, tx: TxId, selection: &Selection) -> Result<CommitReport, Error> {
        let changes = self.changes(tx)?;
        let ws = self.txs.get_mut(&tx).ok_or(Error::TxNotFound(tx))?;
        if ws.state.is_terminal() {
            return Err(Error::InvalidState {
                id: tx,
                state: ws.state,
                expected: "RUNNING or PREVIEW",
            });
        }

        let mut conflicts = Vec::new();
        for path in &ws.conflicts {
            if selection.contains(path) {
                conflicts.push(Conflict {
                    path: path.clone(),
                    kind: ConflictKind::ModifiedOnBoth,
                });
            }
        }
        if !conflicts.is_empty() {
            ws.state = TxState::Conflict;
            return Ok(CommitReport {
                tx,
                committed: Vec::new(),
                skipped: Vec::new(),
                conflicts,
            });
        }

        let mut committed = Vec::new();
        let mut skipped = Vec::new();

        for change in changes {
            let target = change.path().clone();
            if !selection.contains(&target) {
                skipped.push(target);
                continue;
            }
            match change {
                Change::Added { path } | Change::Modified { path } => {
                    if let Some(bytes) = ws.shadow_files.get(&path) {
                        self.host_files.insert(path.clone(), bytes.clone());
                    }
                    committed.push(path);
                }
                Change::Deleted { path } => {
                    self.host_files.remove(&path);
                    committed.push(path);
                }
                Change::Renamed { from, to } => {
                    self.host_files.remove(&from);
                    if let Some(bytes) = ws.shadow_files.get(&to) {
                        self.host_files.insert(to.clone(), bytes.clone());
                    }
                    committed.push(to);
                }
            }
        }

        ws.state = TxState::Committed;
        ws.summary = Some(format!("committed {} file(s)", committed.len()));

        Ok(CommitReport {
            tx,
            committed,
            skipped,
            conflicts: Vec::new(),
        })
    }

    fn resolve(&mut self, tx: TxId, path: &RelPath, resolution: Resolution) -> Result<(), Error> {
        let ws = self.txs.get_mut(&tx).ok_or(Error::TxNotFound(tx))?;
        if !ws.conflicts.remove(path) {
            return Err(Error::PathNotFound { path: path.clone() });
        }
        match resolution {
            Resolution::KeepMine => {
                if let Some(orig) = ws.base_files.get(path) {
                    ws.shadow_files.insert(path.clone(), orig.clone());
                } else {
                    ws.shadow_files.remove(path);
                }
            }
            Resolution::KeepAgent => {}
            Resolution::KeepBoth => {
                if let Some(agent_bytes) = ws.shadow_files.get(path).cloned()
                    && let Ok(copy_path) = RelPath::new(format!("{}.agent", path.as_str()))
                {
                    ws.shadow_files.insert(copy_path, agent_bytes);
                }
                if let Some(orig) = ws.base_files.get(path) {
                    ws.shadow_files.insert(path.clone(), orig.clone());
                }
            }
        }
        if ws.conflicts.is_empty() && ws.state == TxState::Conflict {
            ws.state = TxState::Running;
        }
        Ok(())
    }

    fn rollback(&mut self, tx: TxId) -> Result<(), Error> {
        let ws = self.txs.get_mut(&tx).ok_or(Error::TxNotFound(tx))?;
        if ws.state.is_terminal() {
            return Err(Error::InvalidState {
                id: tx,
                state: ws.state,
                expected: "non-terminal state",
            });
        }
        ws.shadow_files = ws.base_files.clone();
        ws.state = TxState::RolledBack;
        ws.summary = Some("rolled back".to_owned());
        Ok(())
    }

    fn undo(&mut self, tx: TxId) -> Result<TxId, Error> {
        let orig_ws = self.txs.get(&tx).ok_or(Error::TxNotFound(tx))?.clone();
        if orig_ws.state != TxState::Committed {
            return Err(Error::InvalidState {
                id: tx,
                state: orig_ws.state,
                expected: "COMMITTED",
            });
        }
        let undo_tx = self.begin()?;
        let undo_ws = self
            .txs
            .get_mut(&undo_tx)
            .ok_or(Error::TxNotFound(undo_tx))?;
        undo_ws.shadow_files = orig_ws.base_files;
        undo_ws.summary = Some(format!("undo of {tx}"));
        Ok(undo_tx)
    }

    fn history(&self) -> Result<Vec<TxRecord>, Error> {
        Ok(self
            .txs
            .iter()
            .map(|(id, ws)| TxRecord {
                id: *id,
                state: ws.state,
                summary: ws.summary.clone(),
            })
            .collect())
    }
}
