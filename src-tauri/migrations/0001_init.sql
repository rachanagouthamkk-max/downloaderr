-- Downloaderr schema v1

CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Sequential task identifiers per provider (G1, G2 ... / O1, O2 ...).
CREATE TABLE IF NOT EXISTS counters (
    provider   TEXT PRIMARY KEY,
    next_value INTEGER NOT NULL
);

-- Connected accounts. Tokens are NOT stored here: refresh tokens live in the
-- operating system's credential store (Keychain / Credential Manager).
CREATE TABLE IF NOT EXISTS accounts (
    id           TEXT PRIMARY KEY,
    provider     TEXT NOT NULL,
    email        TEXT NOT NULL,
    display_name TEXT,
    added_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    code             TEXT NOT NULL UNIQUE,
    name             TEXT NOT NULL,
    provider         TEXT NOT NULL,
    account_id       TEXT,
    dest_root        TEXT NOT NULL,
    volume_id        TEXT NOT NULL,
    volume_label     TEXT NOT NULL,
    volume_rel       TEXT NOT NULL,
    position         REAL NOT NULL,
    status           TEXT NOT NULL,
    error            TEXT,
    replace_existing INTEGER NOT NULL DEFAULT 0,
    created_at       INTEGER NOT NULL,
    completed_at     INTEGER
);

CREATE INDEX IF NOT EXISTS idx_tasks_position ON tasks(position);

CREATE TABLE IF NOT EXISTS task_files (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id          INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    position         INTEGER NOT NULL,
    remote_id        TEXT NOT NULL,
    drive_id         TEXT,
    resource_key     TEXT,
    name             TEXT NOT NULL,
    remote_path      TEXT NOT NULL,
    local_rel        TEXT NOT NULL,
    mime_type        TEXT,
    size             INTEGER,
    checksum_kind    TEXT,
    checksum         TEXT,
    remote_version   TEXT,
    export_mime      TEXT,
    thumbnail        TEXT,
    status           TEXT NOT NULL,
    downloaded       INTEGER NOT NULL DEFAULT 0,
    attempts         INTEGER NOT NULL DEFAULT 0,
    error            TEXT,
    restart_approved INTEGER NOT NULL DEFAULT 0,
    completed_at     INTEGER
);

CREATE INDEX IF NOT EXISTS idx_files_task ON task_files(task_id, position);

-- Ownership records: every .downloaderr-part file Downloaderr creates is
-- registered here before it is created. Cleanup only deletes files listed
-- here, and only inside the task's destination folder.
CREATE TABLE IF NOT EXISTS part_files (
    file_id    INTEGER PRIMARY KEY REFERENCES task_files(id) ON DELETE CASCADE,
    task_id    INTEGER NOT NULL,
    local_rel  TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

-- Folders Downloaderr created for a task (removed on cancel only if empty).
CREATE TABLE IF NOT EXISTS created_dirs (
    task_id   INTEGER NOT NULL,
    local_rel TEXT NOT NULL,
    PRIMARY KEY (task_id, local_rel)
);

-- Cleanup that must wait until a disconnected drive comes back.
CREATE TABLE IF NOT EXISTS pending_cleanup (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    volume_id  TEXT NOT NULL,
    volume_rel TEXT NOT NULL,
    local_rel  TEXT NOT NULL,
    task_id    INTEGER NOT NULL,
    file_id    INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
