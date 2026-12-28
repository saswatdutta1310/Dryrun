use dryrun_api::Error;
use rusqlite::Connection;

struct Migration {
    version: i64,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: r#"
CREATE TABLE IF NOT EXISTS transactions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    root TEXT NOT NULL,
    state TEXT NOT NULL,
    summary TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_transactions_one_open_per_root
    ON transactions(root)
    WHERE state NOT IN ('COMMITTED', 'ROLLED_BACK');

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tx_id INTEGER NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    from_state TEXT,
    to_state TEXT,
    detail TEXT,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_events_tx_id ON events(tx_id, id);

CREATE TABLE IF NOT EXISTS manifest (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tx_id INTEGER NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    entry_kind TEXT NOT NULL,
    size INTEGER,
    mtime_ns INTEGER,
    mode INTEGER,
    sha256 BLOB,
    UNIQUE(tx_id, rel_path)
);

CREATE TABLE IF NOT EXISTS checkpoints (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tx_id INTEGER NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    label TEXT,
    created_at INTEGER NOT NULL,
    UNIQUE(tx_id, seq)
);

CREATE TABLE IF NOT EXISTS overlay (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tx_id INTEGER NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    checkpoint_id INTEGER REFERENCES checkpoints(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    blob_hash BLOB,
    content BLOB,
    mode INTEGER,
    updated_at INTEGER NOT NULL,
    UNIQUE(tx_id, checkpoint_id, rel_path)
);

CREATE TABLE IF NOT EXISTS whiteouts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tx_id INTEGER NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    checkpoint_id INTEGER REFERENCES checkpoints(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE(tx_id, checkpoint_id, rel_path)
);
"#,
    },
    Migration {
        version: 2,
        sql: r#"
ALTER TABLE manifest ADD COLUMN xxh3_128 BLOB;
ALTER TABLE manifest ADD COLUMN is_sampled INTEGER NOT NULL DEFAULT 0;
"#,
    },
    Migration {
        version: 3,
        sql: r#"
ALTER TABLE transactions ADD COLUMN head_checkpoint_id INTEGER REFERENCES checkpoints(id);
ALTER TABLE checkpoints ADD COLUMN parent_id INTEGER REFERENCES checkpoints(id);

CREATE TABLE IF NOT EXISTS base_blobs (
    tx_id INTEGER NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    blob_hash BLOB,
    PRIMARY KEY (tx_id, rel_path)
);

CREATE TABLE IF NOT EXISTS conflicts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tx_id INTEGER NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    kind TEXT NOT NULL,
    detected_at INTEGER NOT NULL,
    UNIQUE(tx_id, rel_path)
);
"#,
    },
];

pub(crate) fn apply(conn: &mut Connection) -> Result<(), Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at INTEGER NOT NULL
        );",
    )
    .map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to initialize schema_migrations table: {e}"),
    })?;

    for migration in MIGRATIONS {
        let already_applied: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = ?1)",
                [migration.version],
                |row| row.get(0),
            )
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to check migration {}: {e}", migration.version),
            })?;

        if already_applied {
            continue;
        }

        let tx = conn.transaction().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to begin migration {}: {e}", migration.version),
        })?;

        tx.execute_batch(migration.sql).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to apply migration {}: {e}", migration.version),
        })?;

        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, unixepoch())",
            [migration.version],
        )
        .map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to record migration {}: {e}", migration.version),
        })?;

        tx.commit().map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to commit migration {}: {e}", migration.version),
        })?;
    }

    Ok(())
}
