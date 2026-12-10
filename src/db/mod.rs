//! SQLite storage. All access happens on the UI thread through [`Db`].

mod repo;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::Connection;

/// Ordered migrations; index + 1 is the schema version stored in `PRAGMA user_version`.
const MIGRATIONS: &[&str] = &[
    include_str!("schema.sql"),
    include_str!("price_history.sql"),
    include_str!("asset_class_source.sql"),
    include_str!("conversion.sql"),
    include_str!("receipt_dividends.sql"),
    include_str!("announced_proventos.sql"),
];

pub const SERIES_CDI: i64 = 12;
pub const SERIES_IPCA: i64 = 433;

pub struct Db {
    conn: Connection,
}

/// `$FINSH_DB` if set, otherwise the platform data dir (e.g. `~/.local/share/finsh/finsh.db`).
pub fn default_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("FINSH_DB") {
        return Ok(PathBuf::from(p));
    }
    let dirs = directories::ProjectDirs::from("", "", "finsh")
        .context("could not determine a data directory; set FINSH_DB")?;
    Ok(dirs.data_dir().join("finsh.db"))
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn in_memory() -> Result<Db> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Db> {
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let version = usize::try_from(version).unwrap_or(0);
        if version > MIGRATIONS.len() {
            anyhow::bail!(
                "database schema v{version} is newer than this finsh build supports (v{})",
                MIGRATIONS.len()
            );
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)
                .with_context(|| format!("applying migration {}", i + 1))?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(Db { conn })
    }
}
