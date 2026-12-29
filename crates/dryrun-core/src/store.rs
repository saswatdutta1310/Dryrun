use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use dryrun_api::{Error, RelPath, TxId, TxState};
use rusqlite::{Connection, OptionalExtension, params};

use crate::event::{EVENT_KIND_STATE_TRANSITION, TxEvent};
use crate::manifest::{
    EntryKind, ManifestEntry, SAMPLED_HASH_THRESHOLD_BYTES, scan_directory_with_threshold,
};
use crate::migrations;
use crate::state::validate_transition;

const DEFAULT_BUSY_TIMEOUT_MS: u64 = 5_000;
const DB_FILE_NAME: &str = "dryrun.db";

/// Returns the default data directory (`~/.dryrun`).
pub fn default_data_dir() -> Result<PathBuf, Error> {
    let home = dirs::home_dir().ok_or_else(|| Error::Engine {
        path: None,
        message: "unable to determine home directory for default data dir".to_owned(),
    })?;
    Ok(home.join(".dryrun"))
}

/// Configuration for opening a [`Store`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreConfig {
    pub data_dir: PathBuf,
    pub busy_timeout_ms: u64,
}

impl StoreConfig {
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            busy_timeout_ms: DEFAULT_BUSY_TIMEOUT_MS,
        }
    }

    pub fn default_location() -> Result<Self, Error> {
        Ok(Self::new(default_data_dir()?))
    }
}

/// SQLite-backed persistence store for dryrun transactions and metadata.
pub struct Store {
    pub(crate) conn: Connection,
    pub(crate) data_dir: PathBuf,
}

impl Store {
    /// Opens (or creates) the SQLite store at `config.data_dir` and runs migrations.
    pub fn open(config: StoreConfig) -> Result<Self, Error> {
        std::fs::create_dir_all(&config.data_dir).map_err(|e| Error::Engine {
            path: None,
            message: format!(
                "failed to create data directory `{}`: {e}",
                config.data_dir.display()
            ),
        })?;

        let db_path = config.data_dir.join(DB_FILE_NAME);
        let mut conn = Connection::open(&db_path).map_err(|e| Error::Engine {
            path: None,
            message: format!(
                "failed to open sqlite database `{}`: {e}",
                db_path.display()
            ),
        })?;

        configure_pragmas(&conn, config.busy_timeout_ms)?;
        migrations::apply(&mut conn)?;

        let mut store = Self {
            conn,
            data_dir: config.data_dir,
        };
        crate::journal::recover_interrupted_commits(&mut store)?;
        Ok(store)
    }

    /// Opens the store at the default `~/.dryrun` location.
    pub fn open_default() -> Result<Self, Error> {
        Self::open(StoreConfig::default_location()?)
    }

    #[must_use]
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    #[must_use]
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join(DB_FILE_NAME)
    }

    /// Creates a new transaction in `BEGIN` state for `root`.
    ///
    /// Enforces at most one open transaction per root and rejects nested roots
    /// (both ancestors and descendants of any currently open transaction root).
    pub fn create_transaction(&mut self, root: &Path) -> Result<TxId, Error> {
        let normalized = normalize_root(root)?;
        let root_str = path_to_str(&normalized)?;
        let now = unix_timestamp_secs()?;

        let db_tx = self.conn.transaction().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to begin sqlite transaction: {e}"),
        })?;

        {
            let mut stmt = db_tx
                .prepare(
                    "SELECT id, root FROM transactions WHERE state NOT IN ('COMMITTED', 'ROLLED_BACK')",
                )
                .map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to query open transactions: {e}"),
                })?;

            let open_rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to iterate open transactions: {e}"),
                })?;

            for existing_result in open_rows {
                let (raw_existing_id, existing_str) =
                    existing_result.map_err(|e| Error::Engine {
                        path: None,
                        message: format!("failed to read open transaction root: {e}"),
                    })?;
                let existing_id = u64::try_from(raw_existing_id).map_err(|_| Error::Engine {
                    path: None,
                    message: format!("invalid open transaction row id: {raw_existing_id}"),
                })?;
                let existing_tx = TxId::new(existing_id);
                let existing_path = PathBuf::from(&existing_str);
                if existing_path == normalized {
                    return Err(Error::Engine {
                        path: None,
                        message: format!(
                            "an open transaction ({existing_tx}) already exists for folder `{}`; run `dryrun status` or `dryrun rollback` in `{}`",
                            existing_path.display(),
                            existing_path.display(),
                        ),
                    });
                }
                if normalized.starts_with(&existing_path) || existing_path.starts_with(&normalized)
                {
                    return Err(Error::Engine {
                        path: None,
                        message: format!(
                            "nested folder `{}` conflicts with open transaction ({existing_tx}) in `{}`; run `dryrun status` or `dryrun rollback` in `{}`",
                            normalized.display(),
                            existing_path.display(),
                            existing_path.display(),
                        ),
                    });
                }
            }
        }

        let initial_state = state_to_str(TxState::Begin);
        db_tx
            .execute(
                "INSERT INTO transactions (root, state, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)",
                params![root_str, initial_state, now, now],
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to insert transaction: {e}"),
            })?;

        let raw_id = db_tx.last_insert_rowid();
        let tx_id = u64::try_from(raw_id).map_err(|_| Error::Engine {
            path: None,
            message: format!("invalid transaction row id: {raw_id}"),
        })?;

        db_tx.commit().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to commit transaction creation: {e}"),
        })?;

        Ok(TxId::new(tx_id))
    }

    /// Reads the current state of transaction `id`.
    pub fn transaction_state(&self, id: TxId) -> Result<TxState, Error> {
        let raw_id = i64::try_from(id.as_u64()).map_err(|_| Error::TxNotFound(id))?;
        let state_str: Option<String> = self
            .conn
            .query_row(
                "SELECT state FROM transactions WHERE id = ?1",
                [raw_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query transaction {id}: {e}"),
            })?;

        match state_str {
            Some(s) => parse_state(&s),
            None => Err(Error::TxNotFound(id)),
        }
    }

    /// Transitions transaction `id` to `to`, enforcing allowed state transitions.
    pub fn transition(&mut self, id: TxId, to: TxState) -> Result<TxState, Error> {
        let raw_id = i64::try_from(id.as_u64()).map_err(|_| Error::TxNotFound(id))?;
        let now = unix_timestamp_secs()?;

        let db_tx = self.conn.transaction().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to begin sqlite transaction: {e}"),
        })?;

        let current_str: Option<String> = db_tx
            .query_row(
                "SELECT state FROM transactions WHERE id = ?1",
                [raw_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query transaction {id}: {e}"),
            })?;

        let from = match current_str {
            Some(s) => parse_state(&s)?,
            None => return Err(Error::TxNotFound(id)),
        };

        validate_transition(id, from, to)?;

        db_tx
            .execute(
                "UPDATE transactions SET state = ?1, updated_at = ?2 WHERE id = ?3",
                params![state_to_str(to), now, raw_id],
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to update state for {id}: {e}"),
            })?;

        db_tx
            .execute(
                "INSERT INTO events (tx_id, kind, from_state, to_state, detail, created_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5)",
                params![
                    raw_id,
                    EVENT_KIND_STATE_TRANSITION,
                    state_to_str(from),
                    state_to_str(to),
                    now
                ],
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to record state transition event for {id}: {e}"),
            })?;

        db_tx.commit().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to commit state transition for {id}: {e}"),
        })?;

        Ok(to)
    }

    /// Records a custom event for an existing transaction `id`.
    pub fn record_event(
        &mut self,
        id: TxId,
        kind: &str,
        detail: Option<&str>,
    ) -> Result<u64, Error> {
        self.transaction_state(id)?;
        let raw_id = i64::try_from(id.as_u64()).map_err(|_| Error::TxNotFound(id))?;
        let now = unix_timestamp_secs()?;

        self.conn
            .execute(
                "INSERT INTO events (tx_id, kind, from_state, to_state, detail, created_at)
                 VALUES (?1, ?2, NULL, NULL, ?3, ?4)",
                params![raw_id, kind, detail, now],
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to record event for {id}: {e}"),
            })?;

        let raw_event_id = self.conn.last_insert_rowid();
        u64::try_from(raw_event_id).map_err(|_| Error::Engine {
            path: None,
            message: format!("invalid event row id: {raw_event_id}"),
        })
    }

    /// Returns all recorded events for transaction `id` in insertion order.
    pub fn events(&self, id: TxId) -> Result<Vec<TxEvent>, Error> {
        self.transaction_state(id)?;
        let raw_id = i64::try_from(id.as_u64()).map_err(|_| Error::TxNotFound(id))?;

        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, kind, from_state, to_state, detail, created_at
                 FROM events
                 WHERE tx_id = ?1
                 ORDER BY id ASC",
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to prepare events query for {id}: {e}"),
            })?;

        let rows = stmt
            .query_map([raw_id], |row| {
                let raw_event_id: i64 = row.get(0)?;
                let kind: String = row.get(1)?;
                let from_raw: Option<String> = row.get(2)?;
                let to_raw: Option<String> = row.get(3)?;
                let detail: Option<String> = row.get(4)?;
                let created_at: i64 = row.get(5)?;
                Ok((raw_event_id, kind, from_raw, to_raw, detail, created_at))
            })
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query events for {id}: {e}"),
            })?;

        let mut events = Vec::new();
        for row_result in rows {
            let (raw_event_id, kind, from_raw, to_raw, detail, created_at) =
                row_result.map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to read event row for {id}: {e}"),
                })?;

            let event_id = u64::try_from(raw_event_id).map_err(|_| Error::Engine {
                path: None,
                message: format!("invalid event row id: {raw_event_id}"),
            })?;

            let from_state = from_raw.as_deref().map(parse_state).transpose()?;
            let to_state = to_raw.as_deref().map(parse_state).transpose()?;

            events.push(TxEvent {
                id: event_id,
                tx_id: id,
                kind,
                from_state,
                to_state,
                detail,
                created_at,
            });
        }

        Ok(events)
    }

    /// Scans `root` and persists its entries into the `manifest` table for `tx`.
    pub fn scan_manifest(&mut self, tx: TxId, root: &Path) -> Result<Vec<ManifestEntry>, Error> {
        self.scan_manifest_with_threshold(tx, root, SAMPLED_HASH_THRESHOLD_BYTES)
    }

    /// Scans `root` with a custom sampling threshold and persists entries into `manifest` for `tx`.
    pub fn scan_manifest_with_threshold(
        &mut self,
        tx: TxId,
        root: &Path,
        sampled_threshold: u64,
    ) -> Result<Vec<ManifestEntry>, Error> {
        self.transaction_state(tx)?;
        let raw_tx = i64::try_from(tx.as_u64()).map_err(|_| Error::TxNotFound(tx))?;
        let entries = scan_directory_with_threshold(root, sampled_threshold)?;

        let db_tx = self.conn.transaction().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to begin manifest transaction for {tx}: {e}"),
        })?;

        db_tx
            .execute("DELETE FROM manifest WHERE tx_id = ?1", [raw_tx])
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to clear manifest for {tx}: {e}"),
            })?;

        {
            let mut stmt = db_tx
                .prepare(
                    "INSERT INTO manifest (tx_id, rel_path, entry_kind, size, mtime_ns, mode, xxh3_128, is_sampled)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )
                .map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to prepare manifest insert for {tx}: {e}"),
                })?;

            for entry in &entries {
                let size_i64 = i64::try_from(entry.size).map_err(|_| Error::Engine {
                    path: Some(entry.rel_path.clone()),
                    message: format!("file size overflow for `{}`", entry.rel_path),
                })?;
                let mode_i64 = entry.mode.map(i64::from);
                let hash_slice = entry.xxh3_128.as_ref().map(|h| h.as_slice());
                let is_sampled_i64: i64 = i64::from(entry.is_sampled);

                stmt.execute(params![
                    raw_tx,
                    entry.rel_path.as_str(),
                    entry.entry_kind.as_str(),
                    size_i64,
                    entry.mtime_ns,
                    mode_i64,
                    hash_slice,
                    is_sampled_i64,
                ])
                .map_err(|e| Error::Engine {
                    path: Some(entry.rel_path.clone()),
                    message: format!("failed to insert manifest entry `{}`: {e}", entry.rel_path),
                })?;
            }
        }

        db_tx.commit().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to commit manifest for {tx}: {e}"),
        })?;

        Ok(entries)
    }

    /// Returns all manifest entries recorded for `tx`, ordered by `rel_path`.
    pub fn manifest(&self, tx: TxId) -> Result<Vec<ManifestEntry>, Error> {
        self.transaction_state(tx)?;
        let raw_tx = i64::try_from(tx.as_u64()).map_err(|_| Error::TxNotFound(tx))?;

        let mut stmt = self
            .conn
            .prepare(
                "SELECT rel_path, entry_kind, size, mtime_ns, mode, xxh3_128, is_sampled
                 FROM manifest
                 WHERE tx_id = ?1
                 ORDER BY rel_path ASC",
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to prepare manifest query for {tx}: {e}"),
            })?;

        let rows = stmt
            .query_map([raw_tx], |row| {
                let rel_raw: String = row.get(0)?;
                let kind_raw: String = row.get(1)?;
                let size_i64: i64 = row.get(2)?;
                let mtime_ns: i64 = row.get(3)?;
                let mode_i64: Option<i64> = row.get(4)?;
                let hash_blob: Option<Vec<u8>> = row.get(5)?;
                let is_sampled_i64: i64 = row.get(6)?;
                Ok((
                    rel_raw,
                    kind_raw,
                    size_i64,
                    mtime_ns,
                    mode_i64,
                    hash_blob,
                    is_sampled_i64,
                ))
            })
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to query manifest for {tx}: {e}"),
            })?;

        let mut entries = Vec::new();
        for row_result in rows {
            let (rel_raw, kind_raw, size_i64, mtime_ns, mode_i64, hash_blob, is_sampled_i64) =
                row_result.map_err(|e| Error::Engine {
                    path: None,
                    message: format!("failed to read manifest row for {tx}: {e}"),
                })?;

            let rel_path = RelPath::new(rel_raw)?;
            let entry_kind = EntryKind::parse(&kind_raw)?;
            let size = u64::try_from(size_i64).map_err(|_| Error::Engine {
                path: Some(rel_path.clone()),
                message: format!("negative size in manifest for `{rel_path}`"),
            })?;
            let mode = mode_i64
                .map(|m| {
                    u32::try_from(m).map_err(|_| Error::Engine {
                        path: Some(rel_path.clone()),
                        message: format!("invalid mode in manifest for `{rel_path}`"),
                    })
                })
                .transpose()?;
            let xxh3_128 = hash_blob
                .map(|bytes| {
                    <[u8; 16]>::try_from(bytes.as_slice()).map_err(|_| Error::Engine {
                        path: Some(rel_path.clone()),
                        message: format!("invalid XXH3-128 length in manifest for `{rel_path}`"),
                    })
                })
                .transpose()?;

            entries.push(ManifestEntry {
                rel_path,
                entry_kind,
                size,
                mtime_ns,
                mode,
                xxh3_128,
                is_sampled: is_sampled_i64 != 0,
            });
        }

        Ok(entries)
    }

    #[cfg(test)]
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }
}

fn configure_pragmas(conn: &Connection, busy_timeout_ms: u64) -> Result<(), Error> {
    let pragmas = format!(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = {busy_timeout_ms};"
    );
    conn.execute_batch(&pragmas).map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to configure sqlite pragmas: {e}"),
    })
}

pub(crate) fn state_to_str(state: TxState) -> &'static str {
    match state {
        TxState::Begin => "BEGIN",
        TxState::Running => "RUNNING",
        TxState::Preview => "PREVIEW",
        TxState::Preflight => "PREFLIGHT",
        TxState::Committing => "COMMITTING",
        TxState::Committed => "COMMITTED",
        TxState::RolledBack => "ROLLED_BACK",
        TxState::Conflict => "CONFLICT",
    }
}

pub(crate) fn parse_state(raw: &str) -> Result<TxState, Error> {
    match raw {
        "BEGIN" => Ok(TxState::Begin),
        "RUNNING" => Ok(TxState::Running),
        "PREVIEW" => Ok(TxState::Preview),
        "PREFLIGHT" => Ok(TxState::Preflight),
        "COMMITTING" => Ok(TxState::Committing),
        "COMMITTED" => Ok(TxState::Committed),
        "ROLLED_BACK" => Ok(TxState::RolledBack),
        "CONFLICT" => Ok(TxState::Conflict),
        other => Err(Error::Engine {
            path: None,
            message: format!("unknown transaction state in database: `{other}`"),
        }),
    }
}

pub(crate) fn unix_timestamp_secs() -> Result<i64, Error> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| Error::Engine {
            path: None,
            message: format!("system clock before unix epoch: {e}"),
        })?
        .as_secs();
    i64::try_from(secs).map_err(|_| Error::Engine {
        path: None,
        message: "timestamp overflow".to_owned(),
    })
}

pub(crate) fn normalize_root(root: &Path) -> Result<PathBuf, Error> {
    if root.as_os_str().is_empty() {
        return Err(Error::Engine {
            path: None,
            message: "transaction root path cannot be empty".to_owned(),
        });
    }

    if root.exists() {
        return std::fs::canonicalize(root).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to canonicalize root `{}`: {e}", root.display()),
        });
    }

    let abs = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to read current directory: {e}"),
            })?
            .join(root)
    };

    let mut normalized = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => normalized.push(p.as_os_str()),
            Component::RootDir => normalized.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Ok(normalized)
}

pub(crate) fn path_to_str(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| Error::Engine {
        path: None,
        message: format!("path `{}` is not valid UTF-8", path.display()),
    })
}

#[cfg(test)]
mod tests {
    use super::{Store, StoreConfig, default_data_dir};
    use dryrun_api::TxState;
    use tempfile::TempDir;

    fn test_store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let store =
            Store::open(StoreConfig::new(dir.path())).unwrap_or_else(|e| panic!("open store: {e}"));
        (dir, store)
    }

    #[test]
    fn default_data_dir_ends_with_dot_dryrun() {
        let dir = default_data_dir().unwrap_or_else(|e| panic!("default_data_dir: {e}"));
        assert_eq!(dir.file_name().and_then(|n| n.to_str()), Some(".dryrun"));
    }

    #[test]
    fn configures_sqlite_pragmas_and_creates_all_tables() {
        let (_dir, store) = test_store();
        let conn = store.connection();

        let journal_mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("journal_mode: {e}"));
        assert_eq!(journal_mode.to_lowercase(), "wal");

        let synchronous: i64 = conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("synchronous: {e}"));
        assert_eq!(synchronous, 2);

        let foreign_keys: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("foreign_keys: {e}"));
        assert_eq!(foreign_keys, 1);

        let busy_timeout: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("busy_timeout: {e}"));
        assert_eq!(busy_timeout, 5_000);

        for table in [
            "schema_migrations",
            "transactions",
            "events",
            "manifest",
            "checkpoints",
            "overlay",
            "whiteouts",
        ] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                    [table],
                    |r| r.get(0),
                )
                .unwrap_or_else(|e| panic!("check table {table}: {e}"));
            assert!(exists, "expected table `{table}` to exist");
        }
    }

    #[test]
    fn reopening_store_is_idempotent() {
        let dir = TempDir::new().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let store1 =
            Store::open(StoreConfig::new(dir.path())).unwrap_or_else(|e| panic!("open 1: {e}"));
        drop(store1);

        let store2 =
            Store::open(StoreConfig::new(dir.path())).unwrap_or_else(|e| panic!("open 2: {e}"));
        let count: i64 = store2
            .connection()
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("count migrations: {e}"));
        assert_eq!(count, 3);
    }

    #[test]
    fn enforces_one_open_tx_per_root_and_rejects_nested_roots() {
        let (_dir, mut store) = test_store();
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let root = workspace.path().join("project");
        let child = root.join("sub");
        let sibling = workspace.path().join("project-other");
        std::fs::create_dir_all(&child).unwrap_or_else(|e| panic!("mkdir child: {e}"));
        std::fs::create_dir_all(&sibling).unwrap_or_else(|e| panic!("mkdir sibling: {e}"));

        let tx1 = store
            .create_transaction(&root)
            .unwrap_or_else(|e| panic!("create tx1: {e}"));
        assert_eq!(
            store.transaction_state(tx1),
            Ok(TxState::Begin),
            "new transaction starts in BEGIN"
        );

        // Same root while open -> rejected with folder, tx ID, and status/rollback guidance.
        let same_err = match store.create_transaction(&root) {
            Err(e) => e,
            Ok(id) => panic!("expected same root to be blocked, got {id}"),
        };
        let same_msg = same_err.to_string();
        assert!(same_msg.contains(&tx1.to_string()), "got: {same_msg}");
        assert!(
            same_msg.contains(&root.display().to_string()),
            "got: {same_msg}"
        );
        assert!(same_msg.contains("dryrun status"), "got: {same_msg}");
        assert!(same_msg.contains("dryrun rollback"), "got: {same_msg}");

        // Descendant root while open -> rejected with existing folder, tx ID, and guidance.
        let child_err = match store.create_transaction(&child) {
            Err(e) => e,
            Ok(id) => panic!("expected child root to be blocked, got {id}"),
        };
        let child_msg = child_err.to_string();
        assert!(child_msg.contains(&tx1.to_string()), "got: {child_msg}");
        assert!(
            child_msg.contains(&root.display().to_string()),
            "got: {child_msg}"
        );
        assert!(child_msg.contains("dryrun status"), "got: {child_msg}");
        assert!(child_msg.contains("dryrun rollback"), "got: {child_msg}");

        // Ancestor root while open -> rejected.
        assert!(store.create_transaction(workspace.path()).is_err());

        // Sibling root with shared string prefix -> allowed.
        assert!(store.create_transaction(&sibling).is_ok());

        // Transition tx1 to a terminal state, then creating a new tx on root succeeds.
        assert_eq!(
            store.transition(tx1, TxState::RolledBack),
            Ok(TxState::RolledBack)
        );
        assert!(store.create_transaction(&root).is_ok());
    }

    #[test]
    fn store_enforces_every_allowed_and_refused_transition() {
        use crate::state::{ALL_STATES, is_transition_allowed};
        use dryrun_api::{Error, TxId};

        fn reach_state(store: &mut Store, root: &std::path::Path, target: TxState) -> TxId {
            let tx = store
                .create_transaction(root)
                .unwrap_or_else(|e| panic!("create tx: {e}"));
            let path: &[TxState] = match target {
                TxState::Begin => &[],
                TxState::Running => &[TxState::Running],
                TxState::Preview => &[TxState::Running, TxState::Preview],
                TxState::Preflight => &[TxState::Running, TxState::Preflight],
                TxState::Committing => &[TxState::Running, TxState::Preflight, TxState::Committing],
                TxState::Committed => &[
                    TxState::Running,
                    TxState::Preflight,
                    TxState::Committing,
                    TxState::Committed,
                ],
                TxState::RolledBack => &[TxState::RolledBack],
                TxState::Conflict => &[TxState::Running, TxState::Preflight, TxState::Conflict],
            };
            for &step in path {
                store
                    .transition(tx, step)
                    .unwrap_or_else(|e| panic!("reach {target} via {step}: {e}"));
            }
            tx
        }

        let (_dir, mut store) = test_store();
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));

        // Missing transaction returns TxNotFound.
        assert_eq!(
            store.transition(TxId::new(9999), TxState::Running),
            Err(Error::TxNotFound(TxId::new(9999)))
        );

        let mut idx = 0usize;
        for from in ALL_STATES {
            for to in ALL_STATES {
                idx += 1;
                let root = workspace.path().join(format!("ws-{idx}"));
                let tx = reach_state(&mut store, &root, from);
                let result = store.transition(tx, to);

                if is_transition_allowed(from, to) {
                    assert_eq!(result, Ok(to), "expected {from} -> {to} to succeed");
                    assert_eq!(store.transaction_state(tx), Ok(to));
                } else {
                    let before_events = store
                        .events(tx)
                        .unwrap_or_else(|e| panic!("events before: {e}"));
                    assert!(
                        matches!(
                            result,
                            Err(Error::InvalidState { id, state, .. })
                                if id == tx && state == from
                        ),
                        "expected InvalidState for {from} -> {to}, got {result:?}"
                    );
                    assert_eq!(
                        store.transaction_state(tx),
                        Ok(from),
                        "refused transition {from} -> {to} must not mutate state"
                    );
                    assert_eq!(
                        store.events(tx),
                        Ok(before_events),
                        "refused transition {from} -> {to} must not log an event"
                    );
                }
            }
        }
    }

    #[test]
    fn records_state_transition_and_custom_events() {
        use crate::event::EVENT_KIND_STATE_TRANSITION;
        use dryrun_api::{Error, TxId};

        let dir = TempDir::new().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));

        let tx = {
            let mut store = Store::open(StoreConfig::new(dir.path()))
                .unwrap_or_else(|e| panic!("open store: {e}"));

            let tx = store
                .create_transaction(workspace.path())
                .unwrap_or_else(|e| panic!("create tx: {e}"));
            assert_eq!(store.events(tx), Ok(Vec::new()));

            assert_eq!(store.transition(tx, TxState::Running), Ok(TxState::Running));
            assert_eq!(store.transition(tx, TxState::Preview), Ok(TxState::Preview));
            assert!(store.transition(tx, TxState::Committed).is_err());
            assert!(
                store
                    .record_event(tx, "checkpoint_created", Some("cp-1"))
                    .is_ok()
            );
            assert_eq!(
                store.transition(tx, TxState::Preflight),
                Ok(TxState::Preflight)
            );
            assert_eq!(
                store.transition(tx, TxState::Committing),
                Ok(TxState::Committing)
            );
            assert_eq!(
                store.transition(tx, TxState::Committed),
                Ok(TxState::Committed)
            );
            tx
        };

        // Reopen store to confirm events are persisted on disk.
        let store = Store::open(StoreConfig::new(dir.path()))
            .unwrap_or_else(|e| panic!("reopen store: {e}"));

        assert_eq!(
            store.events(TxId::new(9999)),
            Err(Error::TxNotFound(TxId::new(9999)))
        );

        let events = store
            .events(tx)
            .unwrap_or_else(|e| panic!("read events: {e}"));
        assert_eq!(events.len(), 6);

        let expected_pairs = [
            (Some(TxState::Begin), Some(TxState::Running)),
            (Some(TxState::Running), Some(TxState::Preview)),
            (None, None),
            (Some(TxState::Preview), Some(TxState::Preflight)),
            (Some(TxState::Preflight), Some(TxState::Committing)),
            (Some(TxState::Committing), Some(TxState::Committed)),
        ];

        for (idx, (from, to)) in expected_pairs.into_iter().enumerate() {
            assert_eq!(events[idx].tx_id, tx);
            assert_eq!(events[idx].from_state, from);
            assert_eq!(events[idx].to_state, to);
            if from.is_some() {
                assert_eq!(events[idx].kind, EVENT_KIND_STATE_TRANSITION);
                assert_eq!(events[idx].detail, None);
            } else {
                assert_eq!(events[idx].kind, "checkpoint_created");
                assert_eq!(events[idx].detail.as_deref(), Some("cp-1"));
            }
        }
    }

    #[test]
    fn persists_scanned_manifest_entries_in_sqlite() {
        let (_dir, mut store) = test_store();
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(workspace.path().join("hello.txt"), b"hello world")
            .unwrap_or_else(|e| panic!("write hello: {e}"));
        std::fs::write(workspace.path().join("huge.bin"), vec![b'x'; 1024])
            .unwrap_or_else(|e| panic!("write huge: {e}"));

        let tx = store
            .create_transaction(workspace.path())
            .unwrap_or_else(|e| panic!("create tx: {e}"));

        let scanned = store
            .scan_manifest_with_threshold(tx, workspace.path(), 512)
            .unwrap_or_else(|e| panic!("scan manifest: {e}"));
        let stored = store
            .manifest(tx)
            .unwrap_or_else(|e| panic!("read manifest: {e}"));

        assert_eq!(stored, scanned);
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].rel_path.as_str(), "hello.txt");
        assert!(!stored[0].is_sampled);
        assert_eq!(stored[1].rel_path.as_str(), "huge.bin");
        assert!(stored[1].is_sampled);
    }
}
