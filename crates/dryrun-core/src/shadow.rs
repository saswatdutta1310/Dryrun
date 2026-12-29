use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use dryrun_api::{
    Change, CheckpointId, CommitReport, Conflict, ConflictKind, Error, ReadView, RelPath,
    Resolution, Selection, ShadowEngine, TxId, TxRecord, TxState, TxStatus,
};
use rusqlite::{Connection, OptionalExtension, params};
use xxhash_rust::xxh3::xxh3_128;

use crate::blob::{BlobHash, BlobStore};
use crate::failpoint;
use crate::jail::RootJail;
use crate::journal::{
    JournalOp, JournalPhase, cleanup_stage_dir, fsync_dir, read_journal, stage_and_write_journal,
    sync_file_writable, tx_journal_path, tx_undo_dir, write_journal_atomic,
};
use crate::lock::{LockGuard, acquire_locks};
use crate::manifest::{EntryKind, SAMPLED_HASH_THRESHOLD_BYTES, hash_open_file};
use crate::policy::{ensure_not_ignored, ensure_writable_path};
use crate::store::{
    Store, StoreConfig, normalize_root, parse_state, path_to_str, unix_timestamp_secs,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShadowEntry {
    Overlay(BlobHash),
    Whiteout,
    Untouched,
}

impl Store {
    /// Begins a transaction at `root`, scans its manifest, and transitions it to `RUNNING`.
    pub fn begin_at(&mut self, root: &Path) -> Result<TxId, Error> {
        let tx = self.create_transaction(root)?;
        self.scan_manifest(tx, root)?;
        self.transition(tx, TxState::Running)?;
        Ok(tx)
    }

    /// Reads `path` from either the original merge base or the shadow workspace.
    pub fn read(&self, tx: TxId, path: &RelPath, view: ReadView) -> Result<Vec<u8>, Error> {
        let root = self.tx_root(tx)?;
        ensure_not_ignored(&root, path)?;
        let jail = RootJail::new(&root)?;
        let abs_path = jail.resolve(path)?;
        let blobs = BlobStore::new(&self.data_dir)?;

        match view {
            ReadView::Original => self.read_original(tx, path, &abs_path, &blobs),
            ReadView::Shadow => {
                let head = self.head_checkpoint_raw(tx)?;
                let ancestors = ancestor_checkpoints(&self.conn, head)?;
                match effective_shadow_entry(&self.conn, tx, &ancestors, path)? {
                    ShadowEntry::Overlay(hash) => blobs.get(&hash),
                    ShadowEntry::Whiteout => Err(Error::PathNotFound { path: path.clone() }),
                    ShadowEntry::Untouched => self.read_original(tx, path, &abs_path, &blobs),
                }
            }
        }
    }

    /// Writes `contents` to `path` in the shadow workspace, appending a checkpoint.
    pub fn write(&mut self, tx: TxId, path: &RelPath, contents: &[u8]) -> Result<(), Error> {
        self.write_with_mode(tx, path, contents, None)
    }

    pub(crate) fn write_with_mode(
        &mut self,
        tx: TxId,
        path: &RelPath,
        contents: &[u8],
        mode: Option<u32>,
    ) -> Result<(), Error> {
        self.ensure_writable_state(tx)?;
        ensure_writable_path(path)?;
        let root = self.tx_root(tx)?;
        ensure_not_ignored(&root, path)?;
        let jail = RootJail::new(&root)?;
        let abs_path = jail.resolve(path)?;
        let blobs = BlobStore::new(&self.data_dir)?;

        self.capture_base_on_first_touch(tx, path, &abs_path, &blobs)?;

        let new_hash = blobs.put_bytes(contents)?;
        let now = unix_timestamp_secs()?;
        let raw_tx = raw_tx_id(tx)?;
        let mode_i64 = mode.map(i64::from);

        let db_tx = self.conn.transaction().map_err(|e| Error::Engine {
            path: Some(path.clone()),
            message: format!("failed to begin write transaction: {e}"),
        })?;

        let cp_id = append_checkpoint_row(&db_tx, raw_tx, None, now)?;
        db_tx
            .execute(
                "INSERT INTO overlay (tx_id, checkpoint_id, rel_path, blob_hash, content, mode, updated_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)",
                params![
                    raw_tx,
                    cp_id,
                    path.as_str(),
                    new_hash.as_bytes().as_slice(),
                    mode_i64,
                    now
                ],
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to record overlay write for `{path}`: {e}"),
            })?;

        set_head_checkpoint(&db_tx, raw_tx, cp_id, now)?;
        db_tx.commit().map_err(|e| Error::Engine {
            path: Some(path.clone()),
            message: format!("failed to commit shadow write for `{path}`: {e}"),
        })?;

        Ok(())
    }

    /// Marks `path` as deleted via a whiteout in the shadow workspace, appending a checkpoint.
    pub fn delete(&mut self, tx: TxId, path: &RelPath) -> Result<(), Error> {
        self.ensure_writable_state(tx)?;
        ensure_writable_path(path)?;
        let root = self.tx_root(tx)?;
        ensure_not_ignored(&root, path)?;
        let jail = RootJail::new(&root)?;
        let abs_path = jail.resolve(path)?;
        let blobs = BlobStore::new(&self.data_dir)?;

        if !self.exists_in_shadow(tx, path, &abs_path)? {
            return Err(Error::PathNotFound { path: path.clone() });
        }

        self.capture_base_on_first_touch(tx, path, &abs_path, &blobs)?;

        let now = unix_timestamp_secs()?;
        let raw_tx = raw_tx_id(tx)?;

        let db_tx = self.conn.transaction().map_err(|e| Error::Engine {
            path: Some(path.clone()),
            message: format!("failed to begin delete transaction: {e}"),
        })?;

        let cp_id = append_checkpoint_row(&db_tx, raw_tx, None, now)?;
        db_tx
            .execute(
                "INSERT INTO whiteouts (tx_id, checkpoint_id, rel_path, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![raw_tx, cp_id, path.as_str(), now],
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to record whiteout for `{path}`: {e}"),
            })?;

        set_head_checkpoint(&db_tx, raw_tx, cp_id, now)?;
        db_tx.commit().map_err(|e| Error::Engine {
            path: Some(path.clone()),
            message: format!("failed to commit shadow delete for `{path}`: {e}"),
        })?;

        Ok(())
    }

    /// Renames `from` to `to` in the shadow workspace, appending a checkpoint.
    pub fn rename(&mut self, tx: TxId, from: &RelPath, to: &RelPath) -> Result<(), Error> {
        self.ensure_writable_state(tx)?;
        ensure_writable_path(from)?;
        ensure_writable_path(to)?;
        if from == to {
            return Ok(());
        }

        let root = self.tx_root(tx)?;
        ensure_not_ignored(&root, from)?;
        ensure_not_ignored(&root, to)?;
        let jail = RootJail::new(&root)?;
        let abs_from = jail.resolve(from)?;
        let abs_to = jail.resolve(to)?;
        let blobs = BlobStore::new(&self.data_dir)?;

        let data = self.read(tx, from, ReadView::Shadow)?;
        self.capture_base_on_first_touch(tx, from, &abs_from, &blobs)?;
        self.capture_base_on_first_touch(tx, to, &abs_to, &blobs)?;

        let blob_hash = blobs.put_bytes(&data)?;
        let now = unix_timestamp_secs()?;
        let raw_tx = raw_tx_id(tx)?;

        let db_tx = self.conn.transaction().map_err(|e| Error::Engine {
            path: Some(to.clone()),
            message: format!("failed to begin rename transaction: {e}"),
        })?;

        let cp_id = append_checkpoint_row(&db_tx, raw_tx, None, now)?;
        db_tx
            .execute(
                "INSERT INTO whiteouts (tx_id, checkpoint_id, rel_path, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![raw_tx, cp_id, from.as_str(), now],
            )
            .map_err(|e| Error::Engine {
                path: Some(from.clone()),
                message: format!("failed to record rename whiteout for `{from}`: {e}"),
            })?;

        db_tx
            .execute(
                "INSERT INTO overlay (tx_id, checkpoint_id, rel_path, blob_hash, content, mode, updated_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5)",
                params![raw_tx, cp_id, to.as_str(), blob_hash.as_bytes().as_slice(), now],
            )
            .map_err(|e| Error::Engine {
                path: Some(to.clone()),
                message: format!("failed to record rename overlay for `{to}`: {e}"),
            })?;

        set_head_checkpoint(&db_tx, raw_tx, cp_id, now)?;
        db_tx.commit().map_err(|e| Error::Engine {
            path: Some(to.clone()),
            message: format!("failed to commit shadow rename `{from}` -> `{to}`: {e}"),
        })?;

        Ok(())
    }

    /// Computes all effective shadow changes at the current head checkpoint.
    pub fn changes(&self, tx: TxId) -> Result<Vec<Change>, Error> {
        let head = self.head_checkpoint_raw(tx)?;
        let ancestors = ancestor_checkpoints(&self.conn, head)?;
        let raw_tx = raw_tx_id(tx)?;

        let manifest_hashes = self.manifest_file_hashes(raw_tx)?;
        let touched = collect_touched_paths(&self.conn, raw_tx, &ancestors)?;

        let mut deleted: Vec<(RelPath, Option<[u8; 16]>)> = Vec::new();
        let mut added: Vec<(RelPath, [u8; 16])> = Vec::new();
        let mut modified: Vec<RelPath> = Vec::new();

        for (rel, state) in touched {
            match state {
                ShadowEntry::Overlay(hash) => {
                    if manifest_hashes.contains_key(&rel) {
                        modified.push(rel);
                    } else {
                        added.push((rel, *hash.as_bytes()));
                    }
                }
                ShadowEntry::Whiteout => {
                    if let Some(base_hash) = manifest_hashes.get(&rel) {
                        deleted.push((rel, *base_hash));
                    }
                }
                ShadowEntry::Untouched => {}
            }
        }

        let mut result = Vec::new();
        let mut matched_added = vec![false; added.len()];

        for (del_path, del_hash) in deleted {
            let mut paired = false;
            if let Some(expected_hash) = del_hash {
                for (idx, (add_path, add_hash)) in added.iter().enumerate() {
                    if !matched_added[idx] && *add_hash == expected_hash {
                        matched_added[idx] = true;
                        result.push(Change::Renamed {
                            from: del_path.clone(),
                            to: add_path.clone(),
                        });
                        paired = true;
                        break;
                    }
                }
            }
            if !paired {
                result.push(Change::Deleted { path: del_path });
            }
        }

        for (idx, (add_path, _)) in added.into_iter().enumerate() {
            if !matched_added[idx] {
                result.push(Change::Added { path: add_path });
            }
        }

        for mod_path in modified {
            result.push(Change::Modified { path: mod_path });
        }

        result.sort_by(|a, b| a.path().cmp(b.path()));
        Ok(result)
    }

    /// Rolls back transaction `tx` without modifying the real folder.
    pub fn rollback(&mut self, tx: TxId) -> Result<(), Error> {
        self.transition(tx, TxState::RolledBack)?;
        Ok(())
    }

    /// Appends a new checkpoint branching from the current head checkpoint.
    pub fn checkpoint(&mut self, tx: TxId) -> Result<CheckpointId, Error> {
        self.ensure_writable_state(tx)?;
        let raw_tx = raw_tx_id(tx)?;
        let now = unix_timestamp_secs()?;

        let db_tx = self.conn.transaction().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to begin checkpoint transaction for {tx}: {e}"),
        })?;

        let cp_id = append_checkpoint_row(&db_tx, raw_tx, None, now)?;
        set_head_checkpoint(&db_tx, raw_tx, cp_id, now)?;

        db_tx.commit().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to commit checkpoint for {tx}: {e}"),
        })?;

        let raw_u64 = u64::try_from(cp_id).map_err(|_| Error::Engine {
            path: None,
            message: format!("invalid checkpoint id: {cp_id}"),
        })?;
        Ok(CheckpointId::new(raw_u64))
    }

    /// Returns the current head checkpoint for `tx`, if any.
    pub fn head_checkpoint(&self, tx: TxId) -> Result<Option<CheckpointId>, Error> {
        let head = self.head_checkpoint_raw(tx)?;
        head.map(|id| {
            u64::try_from(id)
                .map(CheckpointId::new)
                .map_err(|_| Error::Engine {
                    path: None,
                    message: format!("invalid checkpoint id: {id}"),
                })
        })
        .transpose()
    }

    /// Rewinds `tx`'s head to `checkpoint` so later mutations branch from it.
    pub fn rewind(&mut self, tx: TxId, checkpoint: CheckpointId) -> Result<(), Error> {
        self.ensure_writable_state(tx)?;
        let raw_tx = raw_tx_id(tx)?;
        let raw_cp = i64::try_from(checkpoint.as_u64())
            .map_err(|_| Error::CheckpointNotFound { tx, checkpoint })?;
        let now = unix_timestamp_secs()?;

        let db_tx = self.conn.transaction().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to begin rewind transaction for {tx}: {e}"),
        })?;

        let belongs_to_tx: bool = db_tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM checkpoints WHERE id = ?1 AND tx_id = ?2)",
                params![raw_cp, raw_tx],
                |row| row.get(0),
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to verify {checkpoint} for {tx}: {e}"),
            })?;

        if !belongs_to_tx {
            return Err(Error::CheckpointNotFound { tx, checkpoint });
        }

        set_head_checkpoint(&db_tx, raw_tx, raw_cp, now)?;
        db_tx
            .execute(
                "INSERT INTO events (tx_id, kind, from_state, to_state, detail, created_at)
                 VALUES (?1, 'rewind', NULL, NULL, ?2, ?3)",
                params![raw_tx, checkpoint.to_string(), now],
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to record rewind event for {tx}: {e}"),
            })?;

        db_tx.commit().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to commit rewind for {tx}: {e}"),
        })?;

        Ok(())
    }

    /// Locks all selected paths, re-hashes existing files through their held handles,
    /// and returns any conflicts detected against the scanned manifest.
    pub fn preflight(
        &mut self,
        tx: TxId,
        selection: &Selection,
    ) -> Result<(LockGuard, Vec<Conflict>), Error> {
        self.transition(tx, TxState::Preflight)?;
        let raw_tx = raw_tx_id(tx)?;
        let root = self.tx_root(tx)?;
        let jail = RootJail::new(&root)?;

        let selected: Vec<Change> = self
            .changes(tx)?
            .into_iter()
            .filter(|c| selection_matches_change(selection, c))
            .collect();

        let mut paths = Vec::new();
        for change in &selected {
            match change {
                Change::Added { path } | Change::Modified { path } | Change::Deleted { path } => {
                    paths.push(path.clone());
                }
                Change::Renamed { from, to } => {
                    paths.push(from.clone());
                    paths.push(to.clone());
                }
            }
        }

        let mut guard = acquire_locks(&jail, &paths)?;
        let manifest_meta = self.manifest_file_meta(raw_tx)?;
        let mut detected = Vec::new();
        let existing_conflicts = self.conflicts(tx)?;

        for existing in existing_conflicts {
            if paths.contains(&existing.path) {
                detected.push(existing);
            }
        }

        for change in &selected {
            match change {
                Change::Added { path } => {
                    if let Some(held) = guard.find_mut(path)
                        && held.file_mut().is_some()
                    {
                        detected.push(Conflict {
                            path: path.clone(),
                            kind: ConflictKind::AddedOnBoth,
                        });
                    }
                }
                Change::Modified { path } => {
                    if let Some(kind) =
                        check_held_against_manifest(&mut guard, &manifest_meta, path, false)?
                    {
                        detected.push(Conflict {
                            path: path.clone(),
                            kind,
                        });
                    }
                }
                Change::Deleted { path } => {
                    if let Some(kind) =
                        check_held_against_manifest(&mut guard, &manifest_meta, path, true)?
                    {
                        detected.push(Conflict {
                            path: path.clone(),
                            kind,
                        });
                    }
                }
                Change::Renamed { from, to } => {
                    if let Some(kind) =
                        check_held_against_manifest(&mut guard, &manifest_meta, from, true)?
                    {
                        detected.push(Conflict {
                            path: from.clone(),
                            kind,
                        });
                    }
                    if manifest_meta.contains_key(to) {
                        if let Some(kind) =
                            check_held_against_manifest(&mut guard, &manifest_meta, to, false)?
                        {
                            detected.push(Conflict {
                                path: to.clone(),
                                kind,
                            });
                        }
                    } else if let Some(held) = guard.find_mut(to)
                        && held.file_mut().is_some()
                    {
                        detected.push(Conflict {
                            path: to.clone(),
                            kind: ConflictKind::AddedOnBoth,
                        });
                    }
                }
            }
        }

        for conflict in &detected {
            self.record_conflict(tx, &conflict.path, conflict.kind)?;
        }

        if !detected.is_empty() {
            self.transition(tx, TxState::Conflict)?;
        }

        Ok((guard, detected))
    }

    /// Resolves a recorded conflict for `path` using `resolution`.
    pub fn resolve(
        &mut self,
        tx: TxId,
        path: &RelPath,
        resolution: Resolution,
    ) -> Result<(), Error> {
        let state = self.transaction_state(tx)?;
        if state.is_terminal() {
            return Err(Error::InvalidState {
                id: tx,
                state,
                expected: "non-terminal state",
            });
        }

        let raw_tx = raw_tx_id(tx)?;
        let has_conflict: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM conflicts WHERE tx_id = ?1 AND rel_path = ?2)",
                params![raw_tx, path.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to query conflict for `{path}`: {e}"),
            })?;

        if !has_conflict {
            return Err(Error::PathNotFound { path: path.clone() });
        }

        let root = self.tx_root(tx)?;
        let jail = RootJail::new(&root)?;
        let abs_path = jail.resolve(path)?;
        let blobs = BlobStore::new(&self.data_dir)?;

        match resolution {
            Resolution::KeepMine => {
                self.sync_manifest_and_base_to_host(raw_tx, path, &abs_path, &blobs)?;
                self.clear_shadow_for_path(raw_tx, path)?;
            }
            Resolution::KeepAgent => {
                self.sync_manifest_and_base_to_host(raw_tx, path, &abs_path, &blobs)?;
            }
            Resolution::KeepBoth => {
                if let Ok(agent_bytes) = self.read(tx, path, ReadView::Shadow) {
                    let sibling = self.next_available_agent_path(tx, &jail, path)?;
                    self.sync_manifest_and_base_to_host(raw_tx, path, &abs_path, &blobs)?;
                    self.clear_shadow_for_path(raw_tx, path)?;
                    self.write_overlay_direct(tx, &sibling, &agent_bytes, &blobs)?;
                } else {
                    self.sync_manifest_and_base_to_host(raw_tx, path, &abs_path, &blobs)?;
                    self.clear_shadow_for_path(raw_tx, path)?;
                }
            }
        }

        self.conn
            .execute(
                "DELETE FROM conflicts WHERE tx_id = ?1 AND rel_path = ?2",
                params![raw_tx, path.as_str()],
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to delete resolved conflict for `{path}`: {e}"),
            })?;

        let remaining: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM conflicts WHERE tx_id = ?1",
                [raw_tx],
                |row| row.get(0),
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to count remaining conflicts: {e}"),
            })?;

        if remaining == 0 && self.transaction_state(tx)? == TxState::Conflict {
            self.transition(tx, TxState::Running)?;
        }

        Ok(())
    }

    /// Commits `selection` from `tx` to the real folder using the crash-safe journal protocol.
    pub fn commit(&mut self, tx: TxId, selection: &Selection) -> Result<CommitReport, Error> {
        let all_changes = self.changes(tx)?;
        let (selected, skipped) = partition_selection(&all_changes, selection);

        let (mut guard, conflicts) = self.preflight(tx, selection)?;
        failpoint::hit("after_lock_and_rehash");

        if !conflicts.is_empty() {
            return Ok(CommitReport {
                tx,
                committed: Vec::new(),
                skipped,
                conflicts,
            });
        }

        let root = self.tx_root(tx)?;
        let (mut journal, journal_path) = stage_and_write_journal(self, tx, &root, &selected)?;

        self.transition(tx, TxState::Committing)?;
        failpoint::hit("after_committing_state");

        journal.phase = JournalPhase::BackingUp;
        write_journal_atomic(&journal_path, &journal)?;

        let undo_dir = PathBuf::from(&journal.undo_dir);
        let stage_dir = PathBuf::from(&journal.stage_dir);

        for op in &journal.ops {
            match op {
                JournalOp::Write {
                    path,
                    existed_before: true,
                    undo_rel: Some(undo_rel),
                    ..
                }
                | JournalOp::Delete { path, undo_rel } => {
                    let rel = RelPath::new(path.clone())?;
                    move_to_undo(&mut guard, &root, &undo_dir, &rel, undo_rel)?;
                }
                JournalOp::Write { .. } => {}
                JournalOp::Rename {
                    from,
                    to,
                    undo_from_rel,
                    to_existed_before,
                    undo_to_rel,
                    ..
                } => {
                    let from_rel = RelPath::new(from.clone())?;
                    move_to_undo(&mut guard, &root, &undo_dir, &from_rel, undo_from_rel)?;
                    if *to_existed_before && let Some(u_to) = undo_to_rel {
                        let to_rel = RelPath::new(to.clone())?;
                        move_to_undo(&mut guard, &root, &undo_dir, &to_rel, u_to)?;
                    }
                }
            }
        }
        fsync_dir(&undo_dir)?;
        failpoint::hit("after_undo_move");

        journal.phase = JournalPhase::Applying;
        write_journal_atomic(&journal_path, &journal)?;
        failpoint::hit("before_apply");

        for (idx, op) in journal.ops.iter().enumerate() {
            match op {
                JournalOp::Write {
                    path, staged_rel, ..
                }
                | JournalOp::Rename {
                    to: path,
                    staged_rel,
                    ..
                } => {
                    let rel = RelPath::new(path.clone())?;
                    let src = stage_dir.join(staged_rel);
                    let dest = root.join(path);
                    apply_staged_file(&mut guard, &rel, &src, &dest)?;
                }
                JournalOp::Delete { path, .. } => {
                    let dest = root.join(path);
                    if let Some(parent) = dest.parent() {
                        fsync_dir(parent)?;
                    }
                }
            }
            if idx == 0 {
                failpoint::hit("after_apply_one");
            }
        }
        failpoint::hit("after_apply_all");

        cleanup_stage_dir(&root, &stage_dir);
        fsync_dir(&root)?;

        journal.phase = JournalPhase::Committed;
        write_journal_atomic(&journal_path, &journal)?;
        failpoint::hit("before_mark_committed");

        self.transition(tx, TxState::Committed)?;
        drop(guard);

        let committed = selected.into_iter().map(|c| c.path().clone()).collect();
        Ok(CommitReport {
            tx,
            committed,
            skipped,
            conflicts: Vec::new(),
        })
    }

    /// Creates a new inverse transaction from the saved originals of committed `tx`.
    ///
    /// The returned transaction is in `RUNNING` (or `CONFLICT`) state so the user
    /// can preview changes, resolve any conflicts, and commit or roll back.
    pub fn undo(&mut self, tx: TxId) -> Result<TxId, Error> {
        let state = self.transaction_state(tx)?;
        if state != TxState::Committed {
            return Err(Error::InvalidState {
                id: tx,
                state,
                expected: "COMMITTED",
            });
        }

        let root = self.tx_root(tx)?;
        let journal_path = tx_journal_path(&root, tx);
        let journal = read_journal(&journal_path)?;
        let undo_dir = tx_undo_dir(&root, tx);

        let undo_tx = self.begin_at(&root)?;
        let mut post_commit_conflicts = Vec::new();

        for op in &journal.ops {
            match op {
                JournalOp::Write {
                    path,
                    existed_before: false,
                    ..
                } => {
                    let rel = RelPath::new(path.clone())?;
                    let expected = self.read(tx, &rel, ReadView::Shadow)?;
                    if let Some(kind) = check_post_commit_file(&root.join(path), &expected)? {
                        post_commit_conflicts.push(Conflict {
                            path: rel.clone(),
                            kind,
                        });
                    }
                    self.delete(undo_tx, &rel)?;
                }
                JournalOp::Write {
                    path,
                    existed_before: true,
                    undo_rel: Some(undo_rel),
                    ..
                } => {
                    let rel = RelPath::new(path.clone())?;
                    let expected = self.read(tx, &rel, ReadView::Shadow)?;
                    if let Some(kind) = check_post_commit_file(&root.join(path), &expected)? {
                        post_commit_conflicts.push(Conflict {
                            path: rel.clone(),
                            kind,
                        });
                    }
                    let orig_path = undo_dir.join(undo_rel);
                    let orig_mode = read_file_mode(&orig_path);
                    let orig_bytes = fs::read(&orig_path).map_err(|e| Error::Engine {
                        path: Some(rel.clone()),
                        message: format!("failed to read saved original for `{rel}`: {e}"),
                    })?;
                    self.write_with_mode(undo_tx, &rel, &orig_bytes, orig_mode)?;
                }
                JournalOp::Delete { path, undo_rel } => {
                    let rel = RelPath::new(path.clone())?;
                    if root.join(path).exists() {
                        post_commit_conflicts.push(Conflict {
                            path: rel.clone(),
                            kind: ConflictKind::AddedOnBoth,
                        });
                    }
                    let orig_path = undo_dir.join(undo_rel);
                    let orig_mode = read_file_mode(&orig_path);
                    let orig_bytes = fs::read(&orig_path).map_err(|e| Error::Engine {
                        path: Some(rel.clone()),
                        message: format!("failed to read saved original for `{rel}`: {e}"),
                    })?;
                    self.write_with_mode(undo_tx, &rel, &orig_bytes, orig_mode)?;
                }
                JournalOp::Write { .. } => {}
                JournalOp::Rename {
                    from,
                    to,
                    to_existed_before,
                    undo_to_rel,
                    ..
                } => {
                    let from_rel = RelPath::new(from.clone())?;
                    let to_rel = RelPath::new(to.clone())?;
                    let expected_to = self.read(tx, &to_rel, ReadView::Shadow)?;
                    if let Some(kind) = check_post_commit_file(&root.join(to), &expected_to)? {
                        post_commit_conflicts.push(Conflict {
                            path: to_rel.clone(),
                            kind,
                        });
                    }
                    if root.join(from).exists() {
                        post_commit_conflicts.push(Conflict {
                            path: from_rel.clone(),
                            kind: ConflictKind::AddedOnBoth,
                        });
                    }
                    self.rename(undo_tx, &to_rel, &from_rel)?;
                    if *to_existed_before && let Some(u_to) = undo_to_rel {
                        let orig_to_path = undo_dir.join(u_to);
                        let orig_to_mode = read_file_mode(&orig_to_path);
                        let orig_to = fs::read(&orig_to_path).map_err(|e| Error::Engine {
                            path: Some(to_rel.clone()),
                            message: format!("failed to read saved original for `{to_rel}`: {e}"),
                        })?;
                        self.write_with_mode(undo_tx, &to_rel, &orig_to, orig_to_mode)?;
                    }
                }
            }
        }

        if !post_commit_conflicts.is_empty() {
            for conflict in &post_commit_conflicts {
                self.record_conflict(undo_tx, &conflict.path, conflict.kind)?;
            }
            self.transition(undo_tx, TxState::Preflight)?;
            self.transition(undo_tx, TxState::Conflict)?;
        }

        Ok(undo_tx)
    }

    /// Returns all conflicts recorded for transaction `tx`.
    pub fn conflicts(&self, tx: TxId) -> Result<Vec<Conflict>, Error> {
        self.transaction_state(tx)?;
        let raw_tx = raw_tx_id(tx)?;

        let mut stmt = self
            .conn
            .prepare("SELECT rel_path, kind FROM conflicts WHERE tx_id = ?1 ORDER BY id ASC")
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to prepare conflicts query for {tx}: {e}"),
            })?;

        let rows = stmt
            .query_map([raw_tx], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query conflicts for {tx}: {e}"),
            })?;

        let mut out = Vec::new();
        for r in rows {
            let (rel_raw, kind_raw) = r.map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to read conflict row: {e}"),
            })?;
            let path = RelPath::new(rel_raw)?;
            let kind = parse_conflict_kind(&kind_raw)?;
            out.push(Conflict { path, kind });
        }
        Ok(out)
    }

    /// Returns the status snapshot for transaction `tx`.
    pub fn status(&self, tx: TxId) -> Result<TxStatus, Error> {
        let state = self.transaction_state(tx)?;
        let checkpoint = self.head_checkpoint(tx)?;
        Ok(TxStatus {
            id: tx,
            state,
            checkpoint,
        })
    }

    /// Lists all file paths visible in `tx`'s shadow workspace.
    pub fn list(&self, tx: TxId) -> Result<Vec<RelPath>, Error> {
        let head = self.head_checkpoint_raw(tx)?;
        let ancestors = ancestor_checkpoints(&self.conn, head)?;
        let raw_tx = raw_tx_id(tx)?;

        let manifest_files = self.manifest_file_hashes(raw_tx)?;
        let touched = collect_touched_paths(&self.conn, raw_tx, &ancestors)?;

        let mut visible: BTreeSet<RelPath> = manifest_files.into_keys().collect();
        for (path, state) in touched {
            match state {
                ShadowEntry::Overlay(_) => {
                    visible.insert(path);
                }
                ShadowEntry::Whiteout => {
                    visible.remove(&path);
                }
                ShadowEntry::Untouched => {}
            }
        }

        Ok(visible.into_iter().collect())
    }

    /// Returns the transaction history for `root`, ordered from oldest to newest.
    pub fn history_for_root(&self, root: &Path) -> Result<Vec<TxRecord>, Error> {
        let normalized = normalize_root(root)?;
        let root_str = path_to_str(&normalized)?;

        let mut stmt = self
            .conn
            .prepare("SELECT id, state, summary FROM transactions WHERE root = ?1 ORDER BY id ASC")
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to prepare history query: {e}"),
            })?;

        let rows = stmt
            .query_map([root_str], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query history: {e}"),
            })?;

        let mut records = Vec::new();
        for r in rows {
            let (raw_id, state_raw, summary) = r.map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to read history row: {e}"),
            })?;
            let id_u64 = u64::try_from(raw_id).map_err(|_| Error::Engine {
                path: None,
                message: format!("invalid transaction id in history: {raw_id}"),
            })?;
            records.push(TxRecord {
                id: TxId::new(id_u64),
                state: parse_state(&state_raw)?,
                summary,
            });
        }
        Ok(records)
    }

    pub(crate) fn effective_mode(&self, tx: TxId, path: &RelPath) -> Result<Option<u32>, Error> {
        let raw_tx = raw_tx_id(tx)?;
        let head = self.head_checkpoint_raw(tx)?;
        let ancestors = ancestor_checkpoints(&self.conn, head)?;

        for cp_id in ancestors {
            let overlay_mode: Option<Option<i64>> = self
                .conn
                .query_row(
                    "SELECT mode FROM overlay WHERE tx_id = ?1 AND checkpoint_id = ?2 AND rel_path = ?3",
                    params![raw_tx, cp_id, path.as_str()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| Error::Engine {
                    path: Some(path.clone()),
                    message: format!("failed to query overlay mode for `{path}`: {e}"),
                })?;

            if let Some(Some(mode)) = overlay_mode {
                return Ok(u32::try_from(mode).ok());
            }
        }

        let manifest_mode: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT mode FROM manifest WHERE tx_id = ?1 AND rel_path = ?2",
                params![raw_tx, path.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to query manifest mode for `{path}`: {e}"),
            })?;

        Ok(manifest_mode.flatten().and_then(|m| u32::try_from(m).ok()))
    }

    pub(crate) fn tx_root(&self, tx: TxId) -> Result<PathBuf, Error> {
        let raw_tx = raw_tx_id(tx)?;
        let root_str: Option<String> = self
            .conn
            .query_row(
                "SELECT root FROM transactions WHERE id = ?1",
                [raw_tx],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query root for {tx}: {e}"),
            })?;

        match root_str {
            Some(s) => Ok(PathBuf::from(s)),
            None => Err(Error::TxNotFound(tx)),
        }
    }

    pub(crate) fn head_checkpoint_raw(&self, tx: TxId) -> Result<Option<i64>, Error> {
        let raw_tx = raw_tx_id(tx)?;
        let head: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT head_checkpoint_id FROM transactions WHERE id = ?1",
                [raw_tx],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query head checkpoint for {tx}: {e}"),
            })?;

        head.ok_or(Error::TxNotFound(tx))
    }

    fn ensure_writable_state(&self, tx: TxId) -> Result<(), Error> {
        let state = self.transaction_state(tx)?;
        if matches!(state, TxState::Running | TxState::Preview) {
            return Ok(());
        }
        Err(Error::InvalidState {
            id: tx,
            state,
            expected: "RUNNING or PREVIEW",
        })
    }

    fn read_original(
        &self,
        tx: TxId,
        path: &RelPath,
        abs_path: &Path,
        blobs: &BlobStore,
    ) -> Result<Vec<u8>, Error> {
        let raw_tx = raw_tx_id(tx)?;
        let base_row: Option<Option<Vec<u8>>> = self
            .conn
            .query_row(
                "SELECT blob_hash FROM base_blobs WHERE tx_id = ?1 AND rel_path = ?2",
                params![raw_tx, path.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to query base blob for `{path}`: {e}"),
            })?;

        if let Some(maybe_hash) = base_row {
            return match maybe_hash {
                Some(bytes) => {
                    let hash = parse_blob_hash(&bytes, path)?;
                    blobs.get(&hash)
                }
                None => Err(Error::PathNotFound { path: path.clone() }),
            };
        }

        if abs_path.is_file() {
            return fs::read(abs_path).map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to read `{path}`: {e}"),
            });
        }

        Err(Error::PathNotFound { path: path.clone() })
    }

    fn exists_in_shadow(&self, tx: TxId, path: &RelPath, abs_path: &Path) -> Result<bool, Error> {
        let head = self.head_checkpoint_raw(tx)?;
        let ancestors = ancestor_checkpoints(&self.conn, head)?;
        match effective_shadow_entry(&self.conn, tx, &ancestors, path)? {
            ShadowEntry::Overlay(_) => Ok(true),
            ShadowEntry::Whiteout => Ok(false),
            ShadowEntry::Untouched => {
                let raw_tx = raw_tx_id(tx)?;
                let base_row: Option<Option<Vec<u8>>> = self
                    .conn
                    .query_row(
                        "SELECT blob_hash FROM base_blobs WHERE tx_id = ?1 AND rel_path = ?2",
                        params![raw_tx, path.as_str()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|e| Error::Engine {
                        path: Some(path.clone()),
                        message: format!("failed to query base blob for `{path}`: {e}"),
                    })?;

                match base_row {
                    Some(maybe_hash) => Ok(maybe_hash.is_some()),
                    None => Ok(abs_path.is_file()),
                }
            }
        }
    }

    fn capture_base_on_first_touch(
        &mut self,
        tx: TxId,
        path: &RelPath,
        abs_path: &Path,
        blobs: &BlobStore,
    ) -> Result<(), Error> {
        let raw_tx = raw_tx_id(tx)?;
        let already_captured: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM base_blobs WHERE tx_id = ?1 AND rel_path = ?2)",
                params![raw_tx, path.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to check base_blobs for `{path}`: {e}"),
            })?;

        if already_captured {
            return Ok(());
        }

        struct ManifestRow {
            kind_str: String,
            expected_size: Option<i64>,
            expected_hash: Option<Vec<u8>>,
            is_sampled: i64,
        }

        let manifest_row: Option<ManifestRow> = self
            .conn
            .query_row(
                "SELECT entry_kind, size, xxh3_128, is_sampled
                 FROM manifest
                 WHERE tx_id = ?1 AND rel_path = ?2",
                params![raw_tx, path.as_str()],
                |row| {
                    Ok(ManifestRow {
                        kind_str: row.get(0)?,
                        expected_size: row.get(1)?,
                        expected_hash: row.get(2)?,
                        is_sampled: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to query manifest for `{path}`: {e}"),
            })?;

        let base_hash: Option<BlobHash> = match manifest_row {
            Some(ManifestRow {
                kind_str,
                expected_size,
                expected_hash,
                is_sampled,
            }) => {
                let kind = EntryKind::parse(&kind_str)?;
                if kind != EntryKind::File {
                    self.record_conflict(tx, path, ConflictKind::TypeMismatch)?;
                    return Err(Error::Conflict { path: path.clone() });
                }

                match fs::symlink_metadata(abs_path) {
                    Ok(meta) => {
                        if !meta.is_file() {
                            self.record_conflict(tx, path, ConflictKind::TypeMismatch)?;
                            return Err(Error::Conflict { path: path.clone() });
                        }
                        let actual_size = i64::try_from(meta.len()).unwrap_or(i64::MAX);
                        if expected_size != Some(actual_size) {
                            self.record_conflict(tx, path, ConflictKind::ModifiedOnBoth)?;
                            return Err(Error::Conflict { path: path.clone() });
                        }
                        if is_sampled == 0
                            && let Some(exp_bytes) = expected_hash
                        {
                            let actual_bytes = fs::read(abs_path).map_err(|e| Error::Engine {
                                path: Some(path.clone()),
                                message: format!("failed to read `{path}`: {e}"),
                            })?;
                            let actual_hash = xxh3_128(&actual_bytes).to_le_bytes();
                            if exp_bytes.as_slice() != actual_hash.as_slice() {
                                self.record_conflict(tx, path, ConflictKind::ModifiedOnBoth)?;
                                return Err(Error::Conflict { path: path.clone() });
                            }
                        }
                        Some(blobs.put_file(abs_path)?)
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => {
                        self.record_conflict(
                            tx,
                            path,
                            ConflictKind::DeletedOnHostModifiedInShadow,
                        )?;
                        return Err(Error::Conflict { path: path.clone() });
                    }
                    Err(e) => {
                        return Err(Error::Engine {
                            path: Some(path.clone()),
                            message: format!("failed to stat `{path}`: {e}"),
                        });
                    }
                }
            }
            None => match fs::symlink_metadata(abs_path) {
                Ok(_) => {
                    self.record_conflict(tx, path, ConflictKind::AddedOnBoth)?;
                    return Err(Error::Conflict { path: path.clone() });
                }
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                Err(e) => {
                    return Err(Error::Engine {
                        path: Some(path.clone()),
                        message: format!("failed to stat `{path}`: {e}"),
                    });
                }
            },
        };

        let hash_bytes = base_hash.as_ref().map(|h| h.as_bytes().as_slice());
        self.conn
            .execute(
                "INSERT INTO base_blobs (tx_id, rel_path, blob_hash) VALUES (?1, ?2, ?3)",
                params![raw_tx, path.as_str(), hash_bytes],
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to save base blob for `{path}`: {e}"),
            })?;

        Ok(())
    }

    fn record_conflict(&self, tx: TxId, path: &RelPath, kind: ConflictKind) -> Result<(), Error> {
        let raw_tx = raw_tx_id(tx)?;
        let now = unix_timestamp_secs()?;
        self.conn
            .execute(
                "INSERT INTO conflicts (tx_id, rel_path, kind, detected_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(tx_id, rel_path) DO UPDATE SET kind = excluded.kind, detected_at = excluded.detected_at",
                params![raw_tx, path.as_str(), conflict_kind_to_str(kind), now],
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to record conflict for `{path}`: {e}"),
            })?;
        Ok(())
    }

    fn manifest_file_hashes(
        &self,
        raw_tx: i64,
    ) -> Result<BTreeMap<RelPath, Option<[u8; 16]>>, Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT rel_path, entry_kind, xxh3_128 FROM manifest WHERE tx_id = ?1")
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query manifest hashes: {e}"),
            })?;

        let rows = stmt
            .query_map([raw_tx], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<Vec<u8>>>(2)?,
                ))
            })
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to iterate manifest hashes: {e}"),
            })?;

        let mut map = BTreeMap::new();
        for r in rows {
            let (rel_raw, kind_raw, hash_raw) = r.map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to read manifest row: {e}"),
            })?;
            if EntryKind::parse(&kind_raw)? != EntryKind::File {
                continue;
            }
            let rel = RelPath::new(rel_raw)?;
            let hash = hash_raw.and_then(|b| <[u8; 16]>::try_from(b.as_slice()).ok());
            map.insert(rel, hash);
        }
        Ok(map)
    }

    fn manifest_file_meta(
        &self,
        raw_tx: i64,
    ) -> Result<BTreeMap<RelPath, ManifestFileMeta>, Error> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT rel_path, entry_kind, size, xxh3_128, is_sampled
                 FROM manifest
                 WHERE tx_id = ?1",
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query manifest metadata: {e}"),
            })?;

        let rows = stmt
            .query_map([raw_tx], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<Vec<u8>>>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to iterate manifest metadata: {e}"),
            })?;

        let mut map = BTreeMap::new();
        for r in rows {
            let (rel_raw, kind_raw, size_raw, hash_raw, is_sampled_raw) =
                r.map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to read manifest metadata row: {e}"),
                })?;
            if EntryKind::parse(&kind_raw)? != EntryKind::File {
                continue;
            }
            let rel = RelPath::new(rel_raw)?;
            let size = size_raw.and_then(|s| u64::try_from(s).ok()).unwrap_or(0);
            let hash = hash_raw.and_then(|b| <[u8; 16]>::try_from(b.as_slice()).ok());
            map.insert(
                rel,
                ManifestFileMeta {
                    size,
                    xxh3_128: hash,
                    is_sampled: is_sampled_raw != 0,
                },
            );
        }
        Ok(map)
    }

    fn sync_manifest_and_base_to_host(
        &mut self,
        raw_tx: i64,
        path: &RelPath,
        abs_path: &Path,
        blobs: &BlobStore,
    ) -> Result<(), Error> {
        match fs::symlink_metadata(abs_path) {
            Ok(meta) if meta.is_file() => {
                let mut file = fs::File::open(abs_path).map_err(|e| Error::Engine {
                    path: Some(path.clone()),
                    message: format!("failed to open `{path}`: {e}"),
                })?;
                let (size, hash, is_sampled) =
                    hash_open_file(&mut file, path, SAMPLED_HASH_THRESHOLD_BYTES)?;
                let size_i64 = i64::try_from(size).unwrap_or(i64::MAX);
                let is_sampled_i64 = i64::from(is_sampled);
                let mtime_ns = meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|d| i64::try_from(d.as_nanos()).ok())
                    .unwrap_or(0);

                self.conn
                    .execute(
                        "INSERT INTO manifest (tx_id, rel_path, entry_kind, size, mtime_ns, mode, xxh3_128, is_sampled)
                         VALUES (?1, ?2, 'file', ?3, ?4, NULL, ?5, ?6)
                         ON CONFLICT(tx_id, rel_path) DO UPDATE SET
                             entry_kind = 'file',
                             size = excluded.size,
                             mtime_ns = excluded.mtime_ns,
                             xxh3_128 = excluded.xxh3_128,
                             is_sampled = excluded.is_sampled",
                        params![
                            raw_tx,
                            path.as_str(),
                            size_i64,
                            mtime_ns,
                            hash.as_slice(),
                            is_sampled_i64
                        ],
                    )
                    .map_err(|e| Error::Engine {
                        path: Some(path.clone()),
                        message: format!("failed to sync manifest for `{path}`: {e}"),
                    })?;

                let blob_hash = blobs.put_file(abs_path)?;
                self.conn
                    .execute(
                        "INSERT INTO base_blobs (tx_id, rel_path, blob_hash) VALUES (?1, ?2, ?3)
                         ON CONFLICT(tx_id, rel_path) DO UPDATE SET blob_hash = excluded.blob_hash",
                        params![raw_tx, path.as_str(), blob_hash.as_bytes().as_slice()],
                    )
                    .map_err(|e| Error::Engine {
                        path: Some(path.clone()),
                        message: format!("failed to sync base_blobs for `{path}`: {e}"),
                    })?;
            }
            Ok(_) | Err(_) => {
                self.conn
                    .execute(
                        "DELETE FROM manifest WHERE tx_id = ?1 AND rel_path = ?2",
                        params![raw_tx, path.as_str()],
                    )
                    .map_err(|e| Error::Engine {
                        path: Some(path.clone()),
                        message: format!("failed to delete manifest row for `{path}`: {e}"),
                    })?;
                self.conn
                    .execute(
                        "INSERT INTO base_blobs (tx_id, rel_path, blob_hash) VALUES (?1, ?2, NULL)
                         ON CONFLICT(tx_id, rel_path) DO UPDATE SET blob_hash = NULL",
                        params![raw_tx, path.as_str()],
                    )
                    .map_err(|e| Error::Engine {
                        path: Some(path.clone()),
                        message: format!("failed to clear base_blobs for `{path}`: {e}"),
                    })?;
            }
        }
        Ok(())
    }

    fn clear_shadow_for_path(&mut self, raw_tx: i64, path: &RelPath) -> Result<(), Error> {
        self.conn
            .execute(
                "DELETE FROM overlay WHERE tx_id = ?1 AND rel_path = ?2",
                params![raw_tx, path.as_str()],
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to clear overlay for `{path}`: {e}"),
            })?;
        self.conn
            .execute(
                "DELETE FROM whiteouts WHERE tx_id = ?1 AND rel_path = ?2",
                params![raw_tx, path.as_str()],
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to clear whiteouts for `{path}`: {e}"),
            })?;
        Ok(())
    }

    fn write_overlay_direct(
        &mut self,
        tx: TxId,
        path: &RelPath,
        contents: &[u8],
        blobs: &BlobStore,
    ) -> Result<(), Error> {
        let raw_tx = raw_tx_id(tx)?;
        let now = unix_timestamp_secs()?;
        let new_hash = blobs.put_bytes(contents)?;

        let db_tx = self.conn.transaction().map_err(|e| Error::Engine {
            path: Some(path.clone()),
            message: format!("failed to begin write transaction: {e}"),
        })?;
        let cp_id = append_checkpoint_row(&db_tx, raw_tx, None, now)?;
        db_tx
            .execute(
                "INSERT INTO overlay (tx_id, checkpoint_id, rel_path, blob_hash, content, mode, updated_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5)",
                params![raw_tx, cp_id, path.as_str(), new_hash.as_bytes().as_slice(), now],
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to write overlay for `{path}`: {e}"),
            })?;
        set_head_checkpoint(&db_tx, raw_tx, cp_id, now)?;
        db_tx.commit().map_err(|e| Error::Engine {
            path: Some(path.clone()),
            message: format!("failed to commit overlay write for `{path}`: {e}"),
        })?;
        Ok(())
    }

    fn next_available_agent_path(
        &self,
        tx: TxId,
        jail: &RootJail,
        path: &RelPath,
    ) -> Result<RelPath, Error> {
        let as_str = path.as_str();
        let (dir_prefix, file_name) = match as_str.rsplit_once('/') {
            Some((d, f)) => (Some(d), f),
            None => (None, as_str),
        };
        let (stem, ext) = match file_name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, Some(e)),
            _ => (file_name, None),
        };

        for idx in 0_u32..1000 {
            let suffix = if idx == 0 {
                "dryrun-agent".to_owned()
            } else {
                format!("dryrun-agent-{idx}")
            };
            let candidate_name = match ext {
                Some(e) => format!("{stem}.{suffix}.{e}"),
                None => format!("{stem}.{suffix}"),
            };
            let candidate_str = match dir_prefix {
                Some(d) => format!("{d}/{candidate_name}"),
                None => candidate_name,
            };
            let candidate = RelPath::new(candidate_str)?;
            let abs = jail.resolve(&candidate)?;
            if !self.exists_in_shadow(tx, &candidate, &abs)? && !abs.exists() {
                return Ok(candidate);
            }
        }

        Err(Error::Engine {
            path: Some(path.clone()),
            message: format!("unable to allocate KeepBoth sibling path for `{path}`"),
        })
    }
}

fn selection_matches_change(selection: &Selection, change: &Change) -> bool {
    match change {
        Change::Renamed { from, to } => selection.contains(to) || selection.contains(from),
        _ => selection.contains(change.path()),
    }
}

fn partition_selection(all: &[Change], selection: &Selection) -> (Vec<Change>, Vec<RelPath>) {
    let mut selected = Vec::new();
    let mut skipped = Vec::new();

    for change in all {
        if selection_matches_change(selection, change) {
            selected.push(change.clone());
        } else {
            skipped.push(change.path().clone());
        }
    }

    (selected, skipped)
}

fn move_to_undo(
    guard: &mut LockGuard,
    root: &Path,
    undo_dir: &Path,
    rel: &RelPath,
    undo_rel: &str,
) -> Result<(), Error> {
    #[cfg(windows)]
    guard.release(rel);
    #[cfg(not(windows))]
    let _ = guard;

    let src = root.join(rel.as_str());
    let dest = undo_dir.join(undo_rel);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::Engine {
            path: Some(rel.clone()),
            message: format!("failed to create undo subdir `{}`: {e}", parent.display()),
        })?;
    }
    fs::rename(&src, &dest).map_err(|e| Error::Engine {
        path: Some(rel.clone()),
        message: format!("failed to move `{rel}` to undo backup: {e}"),
    })?;
    if let Some(parent) = dest.parent() {
        fsync_dir(parent)?;
    }
    Ok(())
}

fn apply_staged_file(
    guard: &mut LockGuard,
    rel: &RelPath,
    src: &Path,
    dest: &Path,
) -> Result<(), Error> {
    #[cfg(windows)]
    guard.release(rel);
    #[cfg(not(windows))]
    let _ = guard;

    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::Engine {
            path: Some(rel.clone()),
            message: format!("failed to create target subdir `{}`: {e}", parent.display()),
        })?;
    }
    fs::rename(src, dest).map_err(|e| Error::Engine {
        path: Some(rel.clone()),
        message: format!("failed to move staged file `{rel}` into place: {e}"),
    })?;
    sync_file_writable(dest, Some(rel))?;
    if let Some(parent) = dest.parent() {
        fsync_dir(parent)?;
    }
    Ok(())
}

fn check_post_commit_file(
    disk_path: &Path,
    committed_bytes: &[u8],
) -> Result<Option<ConflictKind>, Error> {
    match fs::read(disk_path) {
        Ok(actual) => {
            if xxh3_128(&actual) != xxh3_128(committed_bytes) {
                Ok(Some(ConflictKind::ModifiedOnBoth))
            } else {
                Ok(None)
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            Ok(Some(ConflictKind::DeletedOnHostModifiedInShadow))
        }
        Err(e) => Err(Error::Engine {
            path: None,
            message: format!(
                "failed to read `{}` during undo check: {e}",
                disk_path.display()
            ),
        }),
    }
}

fn read_file_mode(path: &Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).ok().map(|m| m.permissions().mode())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// [`ShadowEngine`] implementation bound to a single workspace root and [`Store`].
pub struct WorkspaceEngine {
    store: Store,
    root: PathBuf,
}

impl WorkspaceEngine {
    #[must_use]
    pub fn new(store: Store, root: impl Into<PathBuf>) -> Self {
        Self {
            store,
            root: root.into(),
        }
    }

    pub fn open(config: StoreConfig, root: impl Into<PathBuf>) -> Result<Self, Error> {
        let store = Store::open(config)?;
        Ok(Self::new(store, root))
    }

    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }
}

impl ShadowEngine for WorkspaceEngine {
    fn begin(&mut self) -> Result<TxId, Error> {
        self.store.begin_at(&self.root)
    }

    fn status(&self, tx: TxId) -> Result<TxStatus, Error> {
        self.store.status(tx)
    }

    fn list(&self, tx: TxId) -> Result<Vec<RelPath>, Error> {
        self.store.list(tx)
    }

    fn read(&self, tx: TxId, path: &RelPath, view: ReadView) -> Result<Vec<u8>, Error> {
        self.store.read(tx, path, view)
    }

    fn write(&mut self, tx: TxId, path: &RelPath, contents: &[u8]) -> Result<(), Error> {
        self.store.write(tx, path, contents)
    }

    fn delete(&mut self, tx: TxId, path: &RelPath) -> Result<(), Error> {
        self.store.delete(tx, path)
    }

    fn rename(&mut self, tx: TxId, from: &RelPath, to: &RelPath) -> Result<(), Error> {
        self.store.rename(tx, from, to)
    }

    fn checkpoint(&mut self, tx: TxId) -> Result<CheckpointId, Error> {
        self.store.checkpoint(tx)
    }

    fn rewind(&mut self, tx: TxId, checkpoint: CheckpointId) -> Result<(), Error> {
        self.store.rewind(tx, checkpoint)
    }

    fn changes(&self, tx: TxId) -> Result<Vec<Change>, Error> {
        self.store.changes(tx)
    }

    fn commit(&mut self, tx: TxId, selection: &Selection) -> Result<CommitReport, Error> {
        self.store.commit(tx, selection)
    }

    fn resolve(&mut self, tx: TxId, path: &RelPath, resolution: Resolution) -> Result<(), Error> {
        self.store.resolve(tx, path, resolution)
    }

    fn rollback(&mut self, tx: TxId) -> Result<(), Error> {
        self.store.rollback(tx)
    }

    fn undo(&mut self, tx: TxId) -> Result<TxId, Error> {
        self.store.undo(tx)
    }

    fn history(&self) -> Result<Vec<TxRecord>, Error> {
        self.store.history_for_root(&self.root)
    }
}

#[derive(Debug, Clone, Copy)]
struct ManifestFileMeta {
    size: u64,
    xxh3_128: Option<[u8; 16]>,
    is_sampled: bool,
}

fn check_held_against_manifest(
    guard: &mut LockGuard,
    manifest: &BTreeMap<RelPath, ManifestFileMeta>,
    path: &RelPath,
    shadow_deleted: bool,
) -> Result<Option<ConflictKind>, Error> {
    let Some(expected) = manifest.get(path) else {
        return Ok(None);
    };
    let Some(held) = guard.find_mut(path) else {
        return Ok(None);
    };
    let Some(file) = held.file_mut() else {
        return if shadow_deleted {
            Ok(None)
        } else {
            Ok(Some(ConflictKind::DeletedOnHostModifiedInShadow))
        };
    };

    let (actual_size, actual_hash, actual_sampled) =
        hash_open_file(file, path, SAMPLED_HASH_THRESHOLD_BYTES)?;

    let changed = actual_size != expected.size
        || actual_sampled != expected.is_sampled
        || expected.xxh3_128.is_some_and(|exp| exp != actual_hash);

    if changed {
        let kind = if shadow_deleted {
            ConflictKind::ModifiedOnHostDeletedInShadow
        } else {
            ConflictKind::ModifiedOnBoth
        };
        return Ok(Some(kind));
    }

    Ok(None)
}

pub(crate) fn raw_tx_id(tx: TxId) -> Result<i64, Error> {
    i64::try_from(tx.as_u64()).map_err(|_| Error::TxNotFound(tx))
}

pub(crate) fn append_checkpoint_row(
    conn: &Connection,
    raw_tx: i64,
    label: Option<&str>,
    now: i64,
) -> Result<i64, Error> {
    let parent_id: Option<i64> = conn
        .query_row(
            "SELECT head_checkpoint_id FROM transactions WHERE id = ?1",
            [raw_tx],
            |row| row.get(0),
        )
        .map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to read head checkpoint: {e}"),
        })?;

    let next_seq: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM checkpoints WHERE tx_id = ?1",
            [raw_tx],
            |row| row.get(0),
        )
        .map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to compute checkpoint sequence: {e}"),
        })?;

    conn.execute(
        "INSERT INTO checkpoints (tx_id, seq, label, created_at, parent_id)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![raw_tx, next_seq, label, now, parent_id],
    )
    .map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to insert checkpoint: {e}"),
    })?;

    Ok(conn.last_insert_rowid())
}

pub(crate) fn set_head_checkpoint(
    conn: &Connection,
    raw_tx: i64,
    cp_id: i64,
    now: i64,
) -> Result<(), Error> {
    conn.execute(
        "UPDATE transactions SET head_checkpoint_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![cp_id, now, raw_tx],
    )
    .map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to update head checkpoint: {e}"),
    })?;
    Ok(())
}

fn ancestor_checkpoints(conn: &Connection, head: Option<i64>) -> Result<Vec<i64>, Error> {
    let mut chain = Vec::new();
    let mut cur = head;
    while let Some(cp_id) = cur {
        chain.push(cp_id);
        cur = conn
            .query_row(
                "SELECT parent_id FROM checkpoints WHERE id = ?1",
                [cp_id],
                |row| row.get(0),
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to walk checkpoint parent for {cp_id}: {e}"),
            })?;
    }
    Ok(chain)
}

fn effective_shadow_entry(
    conn: &Connection,
    tx: TxId,
    ancestors: &[i64],
    path: &RelPath,
) -> Result<ShadowEntry, Error> {
    let raw_tx = raw_tx_id(tx)?;
    for &cp_id in ancestors {
        let overlay_blob: Option<Option<Vec<u8>>> = conn
            .query_row(
                "SELECT blob_hash FROM overlay WHERE tx_id = ?1 AND checkpoint_id = ?2 AND rel_path = ?3",
                params![raw_tx, cp_id, path.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to query overlay for `{path}`: {e}"),
            })?;

        if let Some(Some(bytes)) = overlay_blob {
            return Ok(ShadowEntry::Overlay(parse_blob_hash(&bytes, path)?));
        }

        let is_whiteout: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM whiteouts WHERE tx_id = ?1 AND checkpoint_id = ?2 AND rel_path = ?3)",
                params![raw_tx, cp_id, path.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| Error::Engine {
                path: Some(path.clone()),
                message: format!("failed to query whiteouts for `{path}`: {e}"),
            })?;

        if is_whiteout {
            return Ok(ShadowEntry::Whiteout);
        }
    }

    Ok(ShadowEntry::Untouched)
}

fn collect_touched_paths(
    conn: &Connection,
    raw_tx: i64,
    ancestors: &[i64],
) -> Result<BTreeMap<RelPath, ShadowEntry>, Error> {
    let mut paths = BTreeSet::new();

    for &cp_id in ancestors {
        {
            let mut stmt = conn
                .prepare("SELECT rel_path FROM overlay WHERE tx_id = ?1 AND checkpoint_id = ?2")
                .map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to list overlay paths: {e}"),
                })?;
            let rows = stmt
                .query_map(params![raw_tx, cp_id], |row| row.get::<_, String>(0))
                .map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to iterate overlay paths: {e}"),
                })?;
            for r in rows {
                let s = r.map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to read overlay path: {e}"),
                })?;
                paths.insert(RelPath::new(s)?);
            }
        }
        {
            let mut stmt = conn
                .prepare("SELECT rel_path FROM whiteouts WHERE tx_id = ?1 AND checkpoint_id = ?2")
                .map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to list whiteout paths: {e}"),
                })?;
            let rows = stmt
                .query_map(params![raw_tx, cp_id], |row| row.get::<_, String>(0))
                .map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to iterate whiteout paths: {e}"),
                })?;
            for r in rows {
                let s = r.map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to read whiteout path: {e}"),
                })?;
                paths.insert(RelPath::new(s)?);
            }
        }
    }

    let tx_id = TxId::new(u64::try_from(raw_tx).unwrap_or(0));
    let mut map = BTreeMap::new();
    for path in paths {
        let entry = effective_shadow_entry(conn, tx_id, ancestors, &path)?;
        map.insert(path, entry);
    }
    Ok(map)
}

fn parse_blob_hash(bytes: &[u8], path: &RelPath) -> Result<BlobHash, Error> {
    let arr = <[u8; 16]>::try_from(bytes).map_err(|_| Error::Engine {
        path: Some(path.clone()),
        message: format!("corrupt blob hash length for `{path}`"),
    })?;
    Ok(BlobHash::from_bytes(arr))
}

fn conflict_kind_to_str(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::ModifiedOnBoth => "modified_on_both",
        ConflictKind::DeletedOnHostModifiedInShadow => "deleted_on_host_modified_in_shadow",
        ConflictKind::ModifiedOnHostDeletedInShadow => "modified_on_host_deleted_in_shadow",
        ConflictKind::AddedOnBoth => "added_on_both",
        ConflictKind::TypeMismatch => "type_mismatch",
    }
}

fn parse_conflict_kind(raw: &str) -> Result<ConflictKind, Error> {
    match raw {
        "modified_on_both" => Ok(ConflictKind::ModifiedOnBoth),
        "deleted_on_host_modified_in_shadow" => Ok(ConflictKind::DeletedOnHostModifiedInShadow),
        "modified_on_host_deleted_in_shadow" => Ok(ConflictKind::ModifiedOnHostDeletedInShadow),
        "added_on_both" => Ok(ConflictKind::AddedOnBoth),
        "type_mismatch" => Ok(ConflictKind::TypeMismatch),
        other => Err(Error::Engine {
            path: None,
            message: format!("unknown conflict kind `{other}`"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use crate::store::{Store, StoreConfig};
    use dryrun_api::{
        Change, CheckpointId, ConflictKind, Error, ReadView, RelPath, Resolution, Selection,
        TxState,
    };
    use tempfile::TempDir;

    fn rel(raw: &str) -> RelPath {
        RelPath::new(raw).unwrap_or_else(|e| panic!("valid rel `{raw}`: {e}"))
    }

    #[test]
    fn writes_reads_deletes_renames_and_tracks_changes_with_merge_base() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("a.txt"), b"original a")
            .unwrap_or_else(|e| panic!("write a: {e}"));
        std::fs::write(workspace.path().join("b.txt"), b"original b")
            .unwrap_or_else(|e| panic!("write b: {e}"));

        let mut store = Store::open(StoreConfig::new(data_dir.path()))
            .unwrap_or_else(|e| panic!("open store: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        // Modify existing file a.txt -> saves original on first touch.
        store
            .write(tx, &rel("a.txt"), b"shadow a")
            .unwrap_or_else(|e| panic!("write a: {e}"));
        assert_eq!(
            store.read(tx, &rel("a.txt"), ReadView::Original),
            Ok(b"original a".to_vec())
        );
        assert_eq!(
            store.read(tx, &rel("a.txt"), ReadView::Shadow),
            Ok(b"shadow a".to_vec())
        );

        // Add new file c.txt.
        store
            .write(tx, &rel("c.txt"), b"new c")
            .unwrap_or_else(|e| panic!("write c: {e}"));

        // Rename b.txt -> b_renamed.txt.
        store
            .rename(tx, &rel("b.txt"), &rel("b_renamed.txt"))
            .unwrap_or_else(|e| panic!("rename b: {e}"));
        assert_eq!(
            store.read(tx, &rel("b.txt"), ReadView::Shadow),
            Err(Error::PathNotFound { path: rel("b.txt") })
        );
        assert_eq!(
            store.read(tx, &rel("b_renamed.txt"), ReadView::Shadow),
            Ok(b"original b".to_vec())
        );

        // Delete c.txt -> whiteout.
        store
            .delete(tx, &rel("c.txt"))
            .unwrap_or_else(|e| panic!("delete c: {e}"));
        assert_eq!(
            store.read(tx, &rel("c.txt"), ReadView::Shadow),
            Err(Error::PathNotFound { path: rel("c.txt") })
        );

        let changes = store.changes(tx).unwrap_or_else(|e| panic!("changes: {e}"));
        assert_eq!(
            changes,
            vec![
                Change::Modified { path: rel("a.txt") },
                Change::Renamed {
                    from: rel("b.txt"),
                    to: rel("b_renamed.txt"),
                },
            ]
        );

        // Rollback transitions to RolledBack.
        assert!(store.rollback(tx).is_ok());
        assert_eq!(store.transaction_state(tx), Ok(TxState::RolledBack));
    }

    #[test]
    fn records_conflict_when_real_file_diverges_from_manifest() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let file_a = workspace.path().join("a.txt");
        std::fs::write(&file_a, b"v1").unwrap_or_else(|e| panic!("write a: {e}"));

        let mut store = Store::open(StoreConfig::new(data_dir.path()))
            .unwrap_or_else(|e| panic!("open store: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        // External process mutates a.txt after manifest scan!
        std::fs::write(&file_a, b"v2-external").unwrap_or_else(|e| panic!("mutate a: {e}"));

        let res = store.write(tx, &rel("a.txt"), b"shadow");
        assert_eq!(res, Err(Error::Conflict { path: rel("a.txt") }));

        let conflicts = store
            .conflicts(tx)
            .unwrap_or_else(|e| panic!("conflicts: {e}"));
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].path, rel("a.txt"));
        assert_eq!(conflicts[0].kind, ConflictKind::ModifiedOnBoth);
    }

    #[test]
    fn rewinds_head_and_branches_subsequent_writes() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("doc.txt"), b"base")
            .unwrap_or_else(|e| panic!("write doc: {e}"));

        let mut store = Store::open(StoreConfig::new(data_dir.path()))
            .unwrap_or_else(|e| panic!("open store: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));
        assert_eq!(store.head_checkpoint(tx), Ok(None));

        // Mutation 1 -> checkpoint cp1
        store
            .write(tx, &rel("doc.txt"), b"v1")
            .unwrap_or_else(|e| panic!("write v1: {e}"));
        let cp1 = store
            .head_checkpoint(tx)
            .unwrap_or_else(|e| panic!("head cp1: {e}"))
            .unwrap_or_else(|| panic!("expected cp1"));

        // Explicit checkpoint + Mutation 2 -> branch A
        let cp_mid = store
            .checkpoint(tx)
            .unwrap_or_else(|e| panic!("checkpoint: {e}"));
        assert_ne!(cp_mid, cp1);

        store
            .write(tx, &rel("doc.txt"), b"branch-a")
            .unwrap_or_else(|e| panic!("write branch-a: {e}"));
        store
            .write(tx, &rel("only_a.txt"), b"a")
            .unwrap_or_else(|e| panic!("write only_a: {e}"));
        let cp_branch_a = store
            .head_checkpoint(tx)
            .unwrap_or_else(|e| panic!("head branch-a: {e}"))
            .unwrap_or_else(|| panic!("expected cp_branch_a"));

        assert_eq!(
            store.read(tx, &rel("doc.txt"), ReadView::Shadow),
            Ok(b"branch-a".to_vec())
        );

        // Rewind to cp1 and write branch B.
        store
            .rewind(tx, cp1)
            .unwrap_or_else(|e| panic!("rewind to cp1: {e}"));
        assert_eq!(store.head_checkpoint(tx), Ok(Some(cp1)));
        assert_eq!(
            store.read(tx, &rel("doc.txt"), ReadView::Shadow),
            Ok(b"v1".to_vec())
        );
        assert_eq!(
            store.read(tx, &rel("only_a.txt"), ReadView::Shadow),
            Err(Error::PathNotFound {
                path: rel("only_a.txt")
            })
        );

        store
            .write(tx, &rel("doc.txt"), b"branch-b")
            .unwrap_or_else(|e| panic!("write branch-b: {e}"));
        assert_eq!(
            store.read(tx, &rel("doc.txt"), ReadView::Shadow),
            Ok(b"branch-b".to_vec())
        );

        // Branch A is still intact and reachable by rewinding to cp_branch_a.
        store
            .rewind(tx, cp_branch_a)
            .unwrap_or_else(|e| panic!("rewind to branch-a: {e}"));
        assert_eq!(
            store.read(tx, &rel("doc.txt"), ReadView::Shadow),
            Ok(b"branch-a".to_vec())
        );
        assert_eq!(
            store.read(tx, &rel("only_a.txt"), ReadView::Shadow),
            Ok(b"a".to_vec())
        );

        // Unknown checkpoint fails with CheckpointNotFound.
        let missing_cp = CheckpointId::new(99_999);
        assert_eq!(
            store.rewind(tx, missing_cp),
            Err(Error::CheckpointNotFound {
                tx,
                checkpoint: missing_cp
            })
        );
    }

    #[test]
    fn preflight_rehashes_through_held_handles_and_detects_same_size_edits() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let target = workspace.path().join("data.txt");
        std::fs::write(&target, b"aaaa").unwrap_or_else(|e| panic!("write target: {e}"));

        let mut store = Store::open(StoreConfig::new(data_dir.path()))
            .unwrap_or_else(|e| panic!("open store: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        // Shadow writes to data.txt while real file still matches manifest.
        store
            .write(tx, &rel("data.txt"), b"shadow-edit")
            .unwrap_or_else(|e| panic!("shadow write: {e}"));

        // Clean preflight -> no conflicts.
        let (guard, conflicts) = store
            .preflight(tx, &Selection::All)
            .unwrap_or_else(|e| panic!("clean preflight: {e}"));
        assert!(conflicts.is_empty());
        assert_eq!(store.transaction_state(tx), Ok(TxState::Preflight));
        drop(guard);

        // External same-size edit on host after begin_at!
        std::fs::write(&target, b"bbbb").unwrap_or_else(|e| panic!("host edit: {e}"));

        // Return to Running, then preflight again -> detects ModifiedOnBoth via re-hash.
        store
            .transition(tx, TxState::Running)
            .unwrap_or_else(|e| panic!("to running: {e}"));
        let (_guard, conflicts) = store
            .preflight(tx, &Selection::All)
            .unwrap_or_else(|e| panic!("conflict preflight: {e}"));
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].path, rel("data.txt"));
        assert_eq!(conflicts[0].kind, ConflictKind::ModifiedOnBoth);
        assert_eq!(store.transaction_state(tx), Ok(TxState::Conflict));
    }

    #[test]
    fn resolves_conflicts_with_keep_mine_keep_agent_and_keep_both() {
        // KeepMine: discards agent's change and keeps host's edit.
        {
            let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
            let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
            let target = workspace.path().join("note.txt");
            std::fs::write(&target, b"v1").unwrap_or_else(|e| panic!("write: {e}"));

            let mut store = Store::open(StoreConfig::new(data_dir.path()))
                .unwrap_or_else(|e| panic!("open: {e}"));
            let tx = store
                .begin_at(workspace.path())
                .unwrap_or_else(|e| panic!("begin: {e}"));
            store
                .write(tx, &rel("note.txt"), b"agent-v2")
                .unwrap_or_else(|e| panic!("write shadow: {e}"));

            std::fs::write(&target, b"host-v2").unwrap_or_else(|e| panic!("host edit: {e}"));
            let (guard, conflicts) = store
                .preflight(tx, &Selection::All)
                .unwrap_or_else(|e| panic!("preflight: {e}"));
            assert_eq!(conflicts.len(), 1);
            drop(guard);

            store
                .resolve(tx, &rel("note.txt"), Resolution::KeepMine)
                .unwrap_or_else(|e| panic!("resolve KeepMine: {e}"));
            assert_eq!(store.transaction_state(tx), Ok(TxState::Running));
            assert_eq!(store.changes(tx), Ok(Vec::new()));
            assert_eq!(
                store.read(tx, &rel("note.txt"), ReadView::Shadow),
                Ok(b"host-v2".to_vec())
            );
        }

        // KeepAgent: keeps agent's shadow change and clears conflict for preflight.
        {
            let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
            let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
            let target = workspace.path().join("note.txt");
            std::fs::write(&target, b"v1").unwrap_or_else(|e| panic!("write: {e}"));

            let mut store = Store::open(StoreConfig::new(data_dir.path()))
                .unwrap_or_else(|e| panic!("open: {e}"));
            let tx = store
                .begin_at(workspace.path())
                .unwrap_or_else(|e| panic!("begin: {e}"));
            store
                .write(tx, &rel("note.txt"), b"agent-v2")
                .unwrap_or_else(|e| panic!("write shadow: {e}"));

            std::fs::write(&target, b"host-v2").unwrap_or_else(|e| panic!("host edit: {e}"));
            let (guard, _) = store
                .preflight(tx, &Selection::All)
                .unwrap_or_else(|e| panic!("preflight: {e}"));
            drop(guard);

            store
                .resolve(tx, &rel("note.txt"), Resolution::KeepAgent)
                .unwrap_or_else(|e| panic!("resolve KeepAgent: {e}"));
            assert_eq!(store.transaction_state(tx), Ok(TxState::Running));
            assert_eq!(
                store.read(tx, &rel("note.txt"), ReadView::Shadow),
                Ok(b"agent-v2".to_vec())
            );
            let (_guard, remaining) = store
                .preflight(tx, &Selection::All)
                .unwrap_or_else(|e| panic!("re-preflight: {e}"));
            assert!(remaining.is_empty());
        }

        // KeepBoth: keeps host file at note.txt and saves agent's version as sibling.
        {
            let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
            let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
            let target = workspace.path().join("note.txt");
            std::fs::write(&target, b"v1").unwrap_or_else(|e| panic!("write: {e}"));

            let mut store = Store::open(StoreConfig::new(data_dir.path()))
                .unwrap_or_else(|e| panic!("open: {e}"));
            let tx = store
                .begin_at(workspace.path())
                .unwrap_or_else(|e| panic!("begin: {e}"));
            store
                .write(tx, &rel("note.txt"), b"agent-v2")
                .unwrap_or_else(|e| panic!("write shadow: {e}"));

            std::fs::write(&target, b"host-v2").unwrap_or_else(|e| panic!("host edit: {e}"));
            let (guard, _) = store
                .preflight(tx, &Selection::All)
                .unwrap_or_else(|e| panic!("preflight: {e}"));
            drop(guard);

            store
                .resolve(tx, &rel("note.txt"), Resolution::KeepBoth)
                .unwrap_or_else(|e| panic!("resolve KeepBoth: {e}"));
            assert_eq!(store.transaction_state(tx), Ok(TxState::Running));
            assert_eq!(
                store.read(tx, &rel("note.txt"), ReadView::Shadow),
                Ok(b"host-v2".to_vec())
            );
            assert_eq!(
                store.read(tx, &rel("note.dryrun-agent.txt"), ReadView::Shadow),
                Ok(b"agent-v2".to_vec())
            );
            assert_eq!(
                store.changes(tx),
                Ok(vec![Change::Added {
                    path: rel("note.dryrun-agent.txt")
                }])
            );
        }
    }

    #[test]
    fn commits_added_modified_deleted_and_renamed_files_with_undo_backup() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("keep.txt"), b"old-keep")
            .unwrap_or_else(|e| panic!("write keep: {e}"));
        std::fs::write(workspace.path().join("remove.txt"), b"bye")
            .unwrap_or_else(|e| panic!("write remove: {e}"));
        std::fs::write(workspace.path().join("old_name.txt"), b"moved")
            .unwrap_or_else(|e| panic!("write old_name: {e}"));

        let mut store =
            Store::open(StoreConfig::new(data_dir.path())).unwrap_or_else(|e| panic!("open: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        store
            .write(tx, &rel("keep.txt"), b"new-keep")
            .unwrap_or_else(|e| panic!("write keep: {e}"));
        store
            .write(tx, &rel("sub/added.txt"), b"added")
            .unwrap_or_else(|e| panic!("write added: {e}"));
        store
            .delete(tx, &rel("remove.txt"))
            .unwrap_or_else(|e| panic!("delete: {e}"));
        store
            .rename(tx, &rel("old_name.txt"), &rel("new_name.txt"))
            .unwrap_or_else(|e| panic!("rename: {e}"));

        let report = store
            .commit(tx, &Selection::All)
            .unwrap_or_else(|e| panic!("commit: {e}"));
        assert!(report.conflicts.is_empty());
        assert!(report.skipped.is_empty());
        assert_eq!(report.committed.len(), 4);
        assert_eq!(store.transaction_state(tx), Ok(TxState::Committed));

        assert_eq!(
            std::fs::read(workspace.path().join("keep.txt"))
                .unwrap_or_else(|e| panic!("read keep: {e}")),
            b"new-keep"
        );
        assert_eq!(
            std::fs::read(workspace.path().join("sub/added.txt"))
                .unwrap_or_else(|e| panic!("read added: {e}")),
            b"added"
        );
        assert!(!workspace.path().join("remove.txt").exists());
        assert!(!workspace.path().join("old_name.txt").exists());
        assert_eq!(
            std::fs::read(workspace.path().join("new_name.txt"))
                .unwrap_or_else(|e| panic!("read new_name: {e}")),
            b"moved"
        );

        assert!(!workspace.path().join(".dryrun_stage").exists());
        let undo_dir = crate::journal::tx_undo_dir(workspace.path(), tx);
        assert_eq!(
            std::fs::read(undo_dir.join("orig/keep.txt"))
                .unwrap_or_else(|e| panic!("read undo keep: {e}")),
            b"old-keep"
        );
        assert_eq!(
            std::fs::read(undo_dir.join("orig/remove.txt"))
                .unwrap_or_else(|e| panic!("read undo remove: {e}")),
            b"bye"
        );
        assert_eq!(
            std::fs::read(undo_dir.join("orig/old_name.txt"))
                .unwrap_or_else(|e| panic!("read undo old_name: {e}")),
            b"moved"
        );
    }

    #[test]
    fn partial_commit_applies_only_selected_and_treats_rename_as_one_unit() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("src.txt"), b"rename-me")
            .unwrap_or_else(|e| panic!("write src: {e}"));
        std::fs::write(workspace.path().join("unselected.txt"), b"stay-old")
            .unwrap_or_else(|e| panic!("write unselected: {e}"));

        let mut store =
            Store::open(StoreConfig::new(data_dir.path())).unwrap_or_else(|e| panic!("open: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        store
            .rename(tx, &rel("src.txt"), &rel("dst.txt"))
            .unwrap_or_else(|e| panic!("rename: {e}"));
        store
            .write(tx, &rel("unselected.txt"), b"shadow-only")
            .unwrap_or_else(|e| panic!("write unselected: {e}"));
        store
            .write(tx, &rel("picked.txt"), b"picked-new")
            .unwrap_or_else(|e| panic!("write picked: {e}"));

        // Select rename by its `from` path plus `picked.txt`; omit `unselected.txt`.
        let selection = Selection::Paths(vec![rel("src.txt"), rel("picked.txt")]);
        let report = store
            .commit(tx, &selection)
            .unwrap_or_else(|e| panic!("partial commit: {e}"));

        assert!(report.conflicts.is_empty());
        assert_eq!(report.skipped, vec![rel("unselected.txt")]);
        assert_eq!(report.committed, vec![rel("dst.txt"), rel("picked.txt")]);

        // Rename applied as one unit, picked.txt written, unselected.txt untouched.
        assert!(!workspace.path().join("src.txt").exists());
        assert_eq!(
            std::fs::read(workspace.path().join("dst.txt"))
                .unwrap_or_else(|e| panic!("read dst: {e}")),
            b"rename-me"
        );
        assert_eq!(
            std::fs::read(workspace.path().join("picked.txt"))
                .unwrap_or_else(|e| panic!("read picked: {e}")),
            b"picked-new"
        );
        assert_eq!(
            std::fs::read(workspace.path().join("unselected.txt"))
                .unwrap_or_else(|e| panic!("read unselected: {e}")),
            b"stay-old"
        );
    }

    #[test]
    fn undo_creates_inverse_transaction_and_restores_all_original_files() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("mod.txt"), b"orig-mod")
            .unwrap_or_else(|e| panic!("write mod: {e}"));
        std::fs::write(workspace.path().join("del.txt"), b"orig-del")
            .unwrap_or_else(|e| panic!("write del: {e}"));
        std::fs::write(workspace.path().join("ren_a.txt"), b"orig-ren")
            .unwrap_or_else(|e| panic!("write ren_a: {e}"));

        let mut store =
            Store::open(StoreConfig::new(data_dir.path())).unwrap_or_else(|e| panic!("open: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        store
            .write(tx, &rel("mod.txt"), b"new-mod")
            .unwrap_or_else(|e| panic!("write mod: {e}"));
        store
            .write(tx, &rel("add.txt"), b"new-add")
            .unwrap_or_else(|e| panic!("write add: {e}"));
        store
            .delete(tx, &rel("del.txt"))
            .unwrap_or_else(|e| panic!("delete del: {e}"));
        store
            .rename(tx, &rel("ren_a.txt"), &rel("ren_b.txt"))
            .unwrap_or_else(|e| panic!("rename: {e}"));

        store
            .commit(tx, &Selection::All)
            .unwrap_or_else(|e| panic!("commit: {e}"));

        let undo_tx = store.undo(tx).unwrap_or_else(|e| panic!("undo: {e}"));
        assert_ne!(undo_tx, tx);
        assert_eq!(store.transaction_state(undo_tx), Ok(TxState::Running));

        let undo_changes = store
            .changes(undo_tx)
            .unwrap_or_else(|e| panic!("undo changes: {e}"));
        assert_eq!(
            undo_changes,
            vec![
                Change::Deleted {
                    path: rel("add.txt")
                },
                Change::Added {
                    path: rel("del.txt")
                },
                Change::Modified {
                    path: rel("mod.txt")
                },
                Change::Renamed {
                    from: rel("ren_b.txt"),
                    to: rel("ren_a.txt"),
                },
            ]
        );

        let report = store
            .commit(undo_tx, &Selection::All)
            .unwrap_or_else(|e| panic!("commit undo: {e}"));
        assert!(report.conflicts.is_empty());
        assert_eq!(store.transaction_state(undo_tx), Ok(TxState::Committed));

        assert_eq!(
            std::fs::read(workspace.path().join("mod.txt"))
                .unwrap_or_else(|e| panic!("read mod: {e}")),
            b"orig-mod"
        );
        assert_eq!(
            std::fs::read(workspace.path().join("del.txt"))
                .unwrap_or_else(|e| panic!("read del: {e}")),
            b"orig-del"
        );
        assert_eq!(
            std::fs::read(workspace.path().join("ren_a.txt"))
                .unwrap_or_else(|e| panic!("read ren_a: {e}")),
            b"orig-ren"
        );
        assert!(!workspace.path().join("add.txt").exists());
        assert!(!workspace.path().join("ren_b.txt").exists());
    }

    #[test]
    fn undo_warns_with_conflict_and_never_overwrites_newer_edits() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let file_path = workspace.path().join("doc.txt");
        std::fs::write(&file_path, b"v1").unwrap_or_else(|e| panic!("write v1: {e}"));

        let mut store =
            Store::open(StoreConfig::new(data_dir.path())).unwrap_or_else(|e| panic!("open: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));
        store
            .write(tx, &rel("doc.txt"), b"v2")
            .unwrap_or_else(|e| panic!("write v2: {e}"));
        store
            .commit(tx, &Selection::All)
            .unwrap_or_else(|e| panic!("commit: {e}"));

        // User edits doc.txt after the commit!
        std::fs::write(&file_path, b"v3-newer-edit").unwrap_or_else(|e| panic!("write v3: {e}"));

        let undo_tx = store.undo(tx).unwrap_or_else(|e| panic!("undo: {e}"));
        assert_eq!(store.transaction_state(undo_tx), Ok(TxState::Conflict));

        let conflicts = store
            .conflicts(undo_tx)
            .unwrap_or_else(|e| panic!("conflicts: {e}"));
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].path, rel("doc.txt"));
        assert_eq!(conflicts[0].kind, ConflictKind::ModifiedOnBoth);

        // Attempting to commit undo_tx must return the conflict and never overwrite v3-newer-edit.
        let report = store
            .commit(undo_tx, &Selection::All)
            .unwrap_or_else(|e| panic!("commit undo: {e}"));
        assert_eq!(report.conflicts, conflicts);
        assert!(report.committed.is_empty());
        assert_eq!(
            std::fs::read(&file_path).unwrap_or_else(|e| panic!("read doc: {e}")),
            b"v3-newer-edit"
        );
    }

    #[test]
    fn history_is_scoped_per_root_and_workspace_engine_implements_shadow_engine() {
        use super::WorkspaceEngine;
        use dryrun_api::ShadowEngine;

        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let ws1 = TempDir::new().unwrap_or_else(|e| panic!("ws1: {e}"));
        let ws2 = TempDir::new().unwrap_or_else(|e| panic!("ws2: {e}"));
        std::fs::write(ws1.path().join("a.txt"), b"v1")
            .unwrap_or_else(|e| panic!("write ws1: {e}"));
        std::fs::write(ws2.path().join("b.txt"), b"other")
            .unwrap_or_else(|e| panic!("write ws2: {e}"));

        // Create a transaction on ws2 using the same store.
        {
            let mut store = Store::open(StoreConfig::new(data_dir.path()))
                .unwrap_or_else(|e| panic!("open: {e}"));
            let tx_ws2 = store
                .begin_at(ws2.path())
                .unwrap_or_else(|e| panic!("begin ws2: {e}"));
            store
                .rollback(tx_ws2)
                .unwrap_or_else(|e| panic!("rollback ws2: {e}"));
        }

        let mut engine = WorkspaceEngine::open(StoreConfig::new(data_dir.path()), ws1.path())
            .unwrap_or_else(|e| panic!("open engine: {e}"));
        let dyn_engine: &mut dyn ShadowEngine = &mut engine;

        let tx1 = dyn_engine.begin().unwrap_or_else(|e| panic!("begin: {e}"));
        dyn_engine
            .write(tx1, &rel("a.txt"), b"v2")
            .unwrap_or_else(|e| panic!("write a: {e}"));
        dyn_engine
            .write(tx1, &rel("c.txt"), b"new")
            .unwrap_or_else(|e| panic!("write c: {e}"));

        assert_eq!(dyn_engine.list(tx1), Ok(vec![rel("a.txt"), rel("c.txt")]));
        dyn_engine
            .commit(tx1, &Selection::All)
            .unwrap_or_else(|e| panic!("commit: {e}"));

        let undo_tx = dyn_engine.undo(tx1).unwrap_or_else(|e| panic!("undo: {e}"));
        dyn_engine
            .rollback(undo_tx)
            .unwrap_or_else(|e| panic!("rollback undo: {e}"));

        let history = dyn_engine
            .history()
            .unwrap_or_else(|e| panic!("history: {e}"));
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].id, tx1);
        assert_eq!(history[0].state, TxState::Committed);
        assert_eq!(history[1].id, undo_tx);
        assert_eq!(history[1].state, TxState::RolledBack);
    }

    #[cfg(unix)]
    #[test]
    fn commit_and_undo_preserve_private_and_executable_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let exec_path = workspace.path().join("run.sh");
        let priv_path = workspace.path().join("secret.txt");

        std::fs::write(&exec_path, b"#!/bin/sh\necho old\n")
            .unwrap_or_else(|e| panic!("write exec: {e}"));
        std::fs::set_permissions(&exec_path, std::fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|e| panic!("chmod exec: {e}"));

        std::fs::write(&priv_path, b"old-secret").unwrap_or_else(|e| panic!("write priv: {e}"));
        std::fs::set_permissions(&priv_path, std::fs::Permissions::from_mode(0o600))
            .unwrap_or_else(|e| panic!("chmod priv: {e}"));

        let mut store =
            Store::open(StoreConfig::new(data_dir.path())).unwrap_or_else(|e| panic!("open: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        store
            .write(tx, &rel("run.sh"), b"#!/bin/sh\necho new\n")
            .unwrap_or_else(|e| panic!("write exec shadow: {e}"));
        store
            .write(tx, &rel("secret.txt"), b"new-secret")
            .unwrap_or_else(|e| panic!("write priv shadow: {e}"));

        store
            .commit(tx, &Selection::All)
            .unwrap_or_else(|e| panic!("commit: {e}"));

        let exec_mode_after_commit = std::fs::metadata(&exec_path)
            .unwrap_or_else(|e| panic!("stat exec: {e}"))
            .permissions()
            .mode()
            & 0o777;
        let priv_mode_after_commit = std::fs::metadata(&priv_path)
            .unwrap_or_else(|e| panic!("stat priv: {e}"))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(exec_mode_after_commit, 0o755);
        assert_eq!(priv_mode_after_commit, 0o600);

        // Now undo and verify permissions are still preserved.
        let undo_tx = store.undo(tx).unwrap_or_else(|e| panic!("undo: {e}"));
        store
            .commit(undo_tx, &Selection::All)
            .unwrap_or_else(|e| panic!("commit undo: {e}"));

        let exec_mode_after_undo = std::fs::metadata(&exec_path)
            .unwrap_or_else(|e| panic!("stat exec undo: {e}"))
            .permissions()
            .mode()
            & 0o777;
        let priv_mode_after_undo = std::fs::metadata(&priv_path)
            .unwrap_or_else(|e| panic!("stat priv undo: {e}"))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(exec_mode_after_undo, 0o755);
        assert_eq!(priv_mode_after_undo, 0o600);
    }

    #[test]
    fn blocks_writes_deletes_and_renames_under_git_directory() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::create_dir_all(workspace.path().join(".git"))
            .unwrap_or_else(|e| panic!("mkdir .git: {e}"));
        std::fs::write(workspace.path().join(".git/config"), b"[core]\n")
            .unwrap_or_else(|e| panic!("write .git/config: {e}"));
        std::fs::write(workspace.path().join("README.md"), b"hi")
            .unwrap_or_else(|e| panic!("write README: {e}"));

        let mut store =
            Store::open(StoreConfig::new(data_dir.path())).unwrap_or_else(|e| panic!("open: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        // Reading, writing, deleting, and renaming under .git/ are all blocked.
        let read_err = match store.read(tx, &rel(".git/config"), ReadView::Shadow) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected .git/config read to be refused"),
        };
        assert!(read_err.contains("skipped"), "got: {read_err}");
        assert!(store.write(tx, &rel(".git/config"), b"evil").is_err());
        assert!(store.write(tx, &rel("sub/.GIT/HEAD"), b"evil").is_err());
        assert!(store.delete(tx, &rel(".git/config")).is_err());
        assert!(
            store
                .rename(tx, &rel("README.md"), &rel(".git/evil"))
                .is_err()
        );
        assert!(
            store
                .rename(tx, &rel(".git/config"), &rel("stolen_config"))
                .is_err()
        );
    }

    #[test]
    fn refuses_reads_and_writes_to_skipped_and_dryrunignore_paths() {
        let data_dir = TempDir::new().unwrap_or_else(|e| panic!("data_dir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join(".dryrunignore"), b"dist/\n*.log\n")
            .unwrap_or_else(|e| panic!("write .dryrunignore: {e}"));
        std::fs::create_dir_all(workspace.path().join("node_modules/pkg"))
            .unwrap_or_else(|e| panic!("mkdir node_modules: {e}"));
        std::fs::write(
            workspace.path().join("node_modules/pkg/index.js"),
            b"module.exports = {};",
        )
        .unwrap_or_else(|e| panic!("write node_modules: {e}"));
        std::fs::create_dir_all(workspace.path().join("target/debug"))
            .unwrap_or_else(|e| panic!("mkdir target: {e}"));
        std::fs::write(workspace.path().join("target/debug/bin"), b"elf")
            .unwrap_or_else(|e| panic!("write target: {e}"));
        std::fs::create_dir_all(workspace.path().join("dist"))
            .unwrap_or_else(|e| panic!("mkdir dist: {e}"));
        std::fs::write(workspace.path().join("dist/app.js"), b"console.log(1);")
            .unwrap_or_else(|e| panic!("write dist: {e}"));
        std::fs::write(workspace.path().join("app.log"), b"info")
            .unwrap_or_else(|e| panic!("write app.log: {e}"));

        let mut store =
            Store::open(StoreConfig::new(data_dir.path())).unwrap_or_else(|e| panic!("open: {e}"));
        let tx = store
            .begin_at(workspace.path())
            .unwrap_or_else(|e| panic!("begin: {e}"));

        for skipped in [
            "node_modules/pkg/index.js",
            "target/debug/bin",
            "dist/app.js",
            "app.log",
        ] {
            let r_err = match store.read(tx, &rel(skipped), ReadView::Shadow) {
                Err(e) => e.to_string(),
                Ok(_) => panic!("expected read of {skipped} to be refused"),
            };
            assert!(
                r_err.contains("skipped") && r_err.contains(skipped),
                "unexpected read error for {skipped}: {r_err}"
            );

            let w_err = match store.write(tx, &rel(skipped), b"modified") {
                Err(e) => e.to_string(),
                Ok(()) => panic!("expected write to {skipped} to be refused"),
            };
            assert!(
                w_err.contains("skipped") && w_err.contains(skipped),
                "unexpected write error for {skipped}: {w_err}"
            );
        }
    }
}
