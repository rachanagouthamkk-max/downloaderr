//! SQLite persistence for the queue, files, ownership records and settings.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use rusqlite::{params, Connection, OptionalExtension};

use crate::domain::status::{FileStatus, ProviderKind, TaskStatus};
use crate::error::AppResult;
use crate::model::{Account, Checksum, ChecksumKind, FileRec, TaskRec};

const MIGRATIONS: &[&str] = &[include_str!("../migrations/0001_init.sql")];

pub struct Database {
    conn: Mutex<Connection>,
}

#[derive(Debug, Clone)]
pub struct PendingCleanup {
    pub id: i64,
    pub volume_id: String,
    pub volume_rel: PathBuf,
    pub local_rel: PathBuf,
    pub task_id: i64,
    pub file_id: i64,
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

fn migrate(conn: &mut Connection) -> AppResult<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate() {
        let v = (i + 1) as i64;
        if v > version {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.execute_batch(&format!("PRAGMA user_version = {v};"))?;
            tx.commit()?;
        }
    }
    Ok(())
}

const TASK_COLUMNS: &str = "id, code, name, provider, account_id, dest_root, volume_id, volume_label, \
     volume_rel, position, status, error, replace_existing, created_at, completed_at";

const FILE_COLUMNS: &str = "id, task_id, position, remote_id, drive_id, resource_key, name, remote_path, \
     local_rel, mime_type, size, checksum_kind, checksum, remote_version, export_mime, thumbnail, status, \
     downloaded, attempts, error, restart_approved, completed_at";

fn task_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRec> {
    let provider: String = r.get(3)?;
    let status: String = r.get(10)?;
    let dest_root: String = r.get(5)?;
    let volume_rel: String = r.get(8)?;
    let replace: i64 = r.get(12)?;
    Ok(TaskRec {
        id: r.get(0)?,
        code: r.get(1)?,
        name: r.get(2)?,
        provider: ProviderKind::parse(&provider).unwrap_or(ProviderKind::Google),
        account_id: r.get(4)?,
        dest_root: PathBuf::from(dest_root),
        volume_id: r.get(6)?,
        volume_label: r.get(7)?,
        volume_rel: PathBuf::from(volume_rel),
        position: r.get(9)?,
        status: TaskStatus::parse(&status).unwrap_or(TaskStatus::Failed),
        error: r.get(11)?,
        replace_existing: replace != 0,
        created_at: r.get(13)?,
        completed_at: r.get(14)?,
        file_ids: Vec::new(),
    })
}

fn file_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<FileRec> {
    let local_rel: String = r.get(8)?;
    let size: Option<i64> = r.get(10)?;
    let ck_kind: Option<String> = r.get(11)?;
    let ck_value: Option<String> = r.get(12)?;
    let status: String = r.get(16)?;
    let downloaded: i64 = r.get(17)?;
    let attempts: i64 = r.get(18)?;
    let restart: i64 = r.get(20)?;
    let checksum = match (ck_kind.as_deref().and_then(ChecksumKind::parse), ck_value) {
        (Some(kind), Some(value)) => Some(Checksum { kind, value }),
        _ => None,
    };
    Ok(FileRec {
        id: r.get(0)?,
        task_id: r.get(1)?,
        position: r.get(2)?,
        remote_id: r.get(3)?,
        drive_id: r.get(4)?,
        resource_key: r.get(5)?,
        name: r.get(6)?,
        remote_path: r.get(7)?,
        local_rel: PathBuf::from(local_rel),
        mime_type: r.get(9)?,
        size: size.map(|s| s.max(0) as u64),
        checksum,
        version: r.get(13)?,
        export_mime: r.get(14)?,
        thumbnail: r.get(15)?,
        status: FileStatus::parse(&status).unwrap_or(FileStatus::Failed),
        downloaded: downloaded.max(0) as u64,
        attempts: attempts.max(0) as u32,
        error: r.get(19)?,
        restart_approved: restart != 0,
        completed_at: r.get(21)?,
        retry_at: None,
    })
}

impl Database {
    pub fn open(path: &Path) -> AppResult<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> AppResult<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> AppResult<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let _mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
        migrate(&mut conn)?;
        Ok(Database {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---- settings --------------------------------------------------------

    pub fn get_setting(&self, key: &str) -> AppResult<Option<String>> {
        let c = self.conn();
        let v = c
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        Ok(v)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> AppResult<()> {
        self.conn().execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ---- accounts --------------------------------------------------------

    pub fn list_accounts(&self) -> AppResult<Vec<Account>> {
        let c = self.conn();
        let mut stmt = c.prepare(
            "SELECT id, provider, email, display_name, added_at FROM accounts ORDER BY added_at",
        )?;
        let rows = stmt.query_map([], |r| {
            let provider: String = r.get(1)?;
            Ok(Account {
                id: r.get(0)?,
                provider: ProviderKind::parse(&provider).unwrap_or(ProviderKind::Google),
                email: r.get(2)?,
                display_name: r.get(3)?,
                added_at: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn upsert_account(&self, a: &Account) -> AppResult<()> {
        self.conn().execute(
            "INSERT INTO accounts(id, provider, email, display_name, added_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET email = excluded.email, display_name = excluded.display_name",
            params![a.id, a.provider.as_str(), a.email, a.display_name, a.added_at],
        )?;
        Ok(())
    }

    pub fn delete_account(&self, id: &str) -> AppResult<()> {
        self.conn().execute("DELETE FROM accounts WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---- tasks & files ---------------------------------------------------

    /// Inserts a task and its files atomically and assigns the next
    /// sequential identifier for the provider (G1, G2 / O1, O2 ...).
    pub fn insert_task(&self, t: &TaskRec, files: &[FileRec]) -> AppResult<(i64, String, Vec<i64>)> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let current: Option<i64> = tx
            .query_row(
                "SELECT next_value FROM counters WHERE provider = ?1",
                params![t.provider.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        let n = current.unwrap_or(1);
        tx.execute(
            "INSERT INTO counters(provider, next_value) VALUES (?1, ?2)
             ON CONFLICT(provider) DO UPDATE SET next_value = excluded.next_value",
            params![t.provider.as_str(), n + 1],
        )?;
        let code = format!("{}{}", t.provider.prefix(), n);
        tx.execute(
            "INSERT INTO tasks(code, name, provider, account_id, dest_root, volume_id, volume_label,
                               volume_rel, position, status, error, replace_existing, created_at, completed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                code,
                t.name,
                t.provider.as_str(),
                t.account_id,
                path_str(&t.dest_root),
                t.volume_id,
                t.volume_label,
                path_str(&t.volume_rel),
                t.position,
                t.status.as_str(),
                t.error,
                t.replace_existing as i64,
                t.created_at,
                t.completed_at
            ],
        )?;
        let task_id = tx.last_insert_rowid();
        let mut ids = Vec::with_capacity(files.len());
        {
            let mut stmt = tx.prepare(
                "INSERT INTO task_files(task_id, position, remote_id, drive_id, resource_key, name, remote_path,
                     local_rel, mime_type, size, checksum_kind, checksum, remote_version, export_mime, thumbnail,
                     status, downloaded, attempts, error, restart_approved, completed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
            )?;
            for f in files {
                stmt.execute(params![
                    task_id,
                    f.position,
                    f.remote_id,
                    f.drive_id,
                    f.resource_key,
                    f.name,
                    f.remote_path,
                    path_str(&f.local_rel),
                    f.mime_type,
                    f.size.map(|s| s as i64),
                    f.checksum.as_ref().map(|c| c.kind.as_str()),
                    f.checksum.as_ref().map(|c| c.value.clone()),
                    f.version,
                    f.export_mime,
                    f.thumbnail,
                    f.status.as_str(),
                    f.downloaded as i64,
                    f.attempts as i64,
                    f.error,
                    f.restart_approved as i64,
                    f.completed_at
                ])?;
                ids.push(tx.last_insert_rowid());
            }
        }
        tx.commit()?;
        Ok((task_id, code, ids))
    }

    pub fn load_tasks(&self) -> AppResult<Vec<TaskRec>> {
        let c = self.conn();
        let sql = format!("SELECT {TASK_COLUMNS} FROM tasks ORDER BY position, id");
        let mut stmt = c.prepare(&sql)?;
        let rows = stmt.query_map([], task_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn load_files(&self) -> AppResult<Vec<FileRec>> {
        let c = self.conn();
        let sql = format!("SELECT {FILE_COLUMNS} FROM task_files ORDER BY task_id, position, id");
        let mut stmt = c.prepare(&sql)?;
        let rows = stmt.query_map([], file_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn save_task(&self, t: &TaskRec) -> AppResult<()> {
        self.conn().execute(
            "UPDATE tasks SET name = ?2, status = ?3, error = ?4, dest_root = ?5, position = ?6,
                              completed_at = ?7, account_id = ?8
             WHERE id = ?1",
            params![
                t.id,
                t.name,
                t.status.as_str(),
                t.error,
                path_str(&t.dest_root),
                t.position,
                t.completed_at,
                t.account_id
            ],
        )?;
        Ok(())
    }

    pub fn save_tasks(&self, tasks: &[TaskRec]) -> AppResult<()> {
        if tasks.is_empty() {
            return Ok(());
        }
        let mut c = self.conn();
        let tx = c.transaction()?;
        {
            let mut stmt = tx.prepare(
                "UPDATE tasks SET name = ?2, status = ?3, error = ?4, dest_root = ?5, position = ?6,
                                  completed_at = ?7, account_id = ?8
                 WHERE id = ?1",
            )?;
            for t in tasks {
                stmt.execute(params![
                    t.id,
                    t.name,
                    t.status.as_str(),
                    t.error,
                    path_str(&t.dest_root),
                    t.position,
                    t.completed_at,
                    t.account_id
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_task(&self, id: i64) -> AppResult<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM part_files WHERE task_id = ?1", params![id])?;
        tx.execute("DELETE FROM created_dirs WHERE task_id = ?1", params![id])?;
        tx.execute("DELETE FROM task_files WHERE task_id = ?1", params![id])?;
        tx.execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn save_files(&self, files: &[FileRec]) -> AppResult<()> {
        if files.is_empty() {
            return Ok(());
        }
        let mut c = self.conn();
        let tx = c.transaction()?;
        {
            let mut stmt = tx.prepare(
                "UPDATE task_files SET status = ?2, downloaded = ?3, attempts = ?4, error = ?5,
                     restart_approved = ?6, completed_at = ?7, size = ?8, local_rel = ?9, remote_version = ?10
                 WHERE id = ?1",
            )?;
            for f in files {
                stmt.execute(params![
                    f.id,
                    f.status.as_str(),
                    f.downloaded as i64,
                    f.attempts as i64,
                    f.error,
                    f.restart_approved as i64,
                    f.completed_at,
                    f.size.map(|s| s as i64),
                    path_str(&f.local_rel),
                    f.version
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn save_progress(&self, progress: &[(i64, u64)]) -> AppResult<()> {
        if progress.is_empty() {
            return Ok(());
        }
        let mut c = self.conn();
        let tx = c.transaction()?;
        {
            let mut stmt = tx.prepare("UPDATE task_files SET downloaded = ?2 WHERE id = ?1")?;
            for (id, bytes) in progress {
                stmt.execute(params![id, *bytes as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ---- ownership records ----------------------------------------------

    pub fn record_part(&self, file_id: i64, task_id: i64, part_rel: &Path, now: i64) -> AppResult<()> {
        self.conn().execute(
            "INSERT INTO part_files(file_id, task_id, local_rel, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(file_id) DO UPDATE SET local_rel = excluded.local_rel",
            params![file_id, task_id, path_str(part_rel), now],
        )?;
        Ok(())
    }

    /// The registered partial file of a file (relative to its destination).
    pub fn part_for(&self, file_id: i64) -> AppResult<Option<PathBuf>> {
        let c = self.conn();
        let v = c
            .query_row(
                "SELECT local_rel FROM part_files WHERE file_id = ?1",
                params![file_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(v.map(PathBuf::from))
    }

    pub fn remove_part(&self, file_id: i64) -> AppResult<()> {
        self.conn()
            .execute("DELETE FROM part_files WHERE file_id = ?1", params![file_id])?;
        Ok(())
    }

    pub fn record_created_dir(&self, task_id: i64, rel: &Path) -> AppResult<()> {
        self.conn().execute(
            "INSERT OR IGNORE INTO created_dirs(task_id, local_rel) VALUES (?1, ?2)",
            params![task_id, path_str(rel)],
        )?;
        Ok(())
    }

    pub fn created_dirs(&self, task_id: i64) -> AppResult<Vec<PathBuf>> {
        let c = self.conn();
        let mut stmt = c.prepare("SELECT local_rel FROM created_dirs WHERE task_id = ?1")?;
        let rows = stmt.query_map(params![task_id], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(PathBuf::from(row?));
        }
        Ok(out)
    }

    pub fn clear_created_dirs(&self, task_id: i64) -> AppResult<()> {
        self.conn()
            .execute("DELETE FROM created_dirs WHERE task_id = ?1", params![task_id])?;
        Ok(())
    }

    pub fn add_pending_cleanup(
        &self,
        volume_id: &str,
        volume_rel: &Path,
        part_rel: &Path,
        task_id: i64,
        file_id: i64,
        now: i64,
    ) -> AppResult<()> {
        self.conn().execute(
            "INSERT INTO pending_cleanup(volume_id, volume_rel, local_rel, task_id, file_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![volume_id, path_str(volume_rel), path_str(part_rel), task_id, file_id, now],
        )?;
        Ok(())
    }

    pub fn pending_cleanups(&self) -> AppResult<Vec<PendingCleanup>> {
        let c = self.conn();
        let mut stmt = c.prepare(
            "SELECT id, volume_id, volume_rel, local_rel, task_id, file_id FROM pending_cleanup ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            let volume_rel: String = r.get(2)?;
            let local_rel: String = r.get(3)?;
            Ok(PendingCleanup {
                id: r.get(0)?,
                volume_id: r.get(1)?,
                volume_rel: PathBuf::from(volume_rel),
                local_rel: PathBuf::from(local_rel),
                task_id: r.get(4)?,
                file_id: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn remove_pending_cleanup(&self, id: i64) -> AppResult<()> {
        self.conn()
            .execute("DELETE FROM pending_cleanup WHERE id = ?1", params![id])?;
        Ok(())
    }
}
