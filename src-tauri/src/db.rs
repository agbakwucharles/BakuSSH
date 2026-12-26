//! SQLite persistence with versioned migrations. Credentials are never written here.

use crate::{
    error::{AppError, ErrorKind, Result},
    models::*,
    settings::Settings,
};
use rusqlite::{Connection as Sqlite, OptionalExtension, Row, params};
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

/// Append only: never edit a migration that has shipped.
const MIGRATIONS: &[&str] = &[r#"
CREATE TABLE groups (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL CHECK (length(name) > 0),
  parent_id TEXT REFERENCES groups(id) ON DELETE SET NULL
);
CREATE TABLE connections (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  host TEXT NOT NULL CHECK (length(host) > 0),
  port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
  username TEXT NOT NULL CHECK (length(username) > 0),
  auth_type TEXT NOT NULL CHECK (auth_type IN ('password','key','agent')),
  key_path TEXT,
  group_id TEXT REFERENCES groups(id) ON DELETE SET NULL,
  favorite INTEGER NOT NULL DEFAULT 0,
  jump_id TEXT REFERENCES connections(id) ON DELETE SET NULL,
  keepalive_secs INTEGER,
  timeout_secs INTEGER,
  auto_reconnect INTEGER NOT NULL DEFAULT 0,
  notes TEXT NOT NULL DEFAULT '',
  last_connected_at INTEGER
);
CREATE INDEX idx_connections_group ON connections(group_id);
CREATE TABLE connection_history (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  connection_id TEXT REFERENCES connections(id) ON DELETE SET NULL,
  label TEXT NOT NULL,
  started_at INTEGER NOT NULL,
  outcome TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX idx_history_started ON connection_history(started_at DESC);
CREATE TABLE preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE known_hosts (
  host TEXT NOT NULL, port INTEGER NOT NULL, key_type TEXT NOT NULL,
  fingerprint TEXT NOT NULL, added_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL,
  PRIMARY KEY (host, port, key_type)
);
CREATE TABLE snippets (
  id TEXT PRIMARY KEY, name TEXT NOT NULL CHECK (length(name) > 0), category TEXT NOT NULL,
  command TEXT NOT NULL CHECK (length(command) > 0), description TEXT NOT NULL DEFAULT '',
  favorite INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_snippets_category ON snippets(category);
CREATE TABLE tunnels (
  id TEXT PRIMARY KEY, name TEXT NOT NULL,
  connection_id TEXT NOT NULL REFERENCES connections(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('local','remote','dynamic')),
  bind_host TEXT NOT NULL, bind_port INTEGER NOT NULL CHECK (bind_port BETWEEN 1 AND 65535),
  target_host TEXT NOT NULL DEFAULT '', target_port INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE transfer_history (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, source TEXT NOT NULL, destination TEXT NOT NULL,
  bytes INTEGER NOT NULL, files INTEGER NOT NULL, status TEXT NOT NULL, error TEXT,
  started_at INTEGER NOT NULL, finished_at INTEGER NOT NULL
);
CREATE INDEX idx_transfer_finished ON transfer_history(finished_at DESC);
CREATE TABLE sync_profiles (
  id TEXT PRIMARY KEY, name TEXT NOT NULL,
  connection_id TEXT NOT NULL REFERENCES connections(id) ON DELETE CASCADE,
  local_path TEXT NOT NULL, remote_path TEXT NOT NULL, options TEXT NOT NULL
);
CREATE TABLE sync_state (
  pair TEXT NOT NULL, rel TEXT NOT NULL, size INTEGER NOT NULL,
  local_mtime INTEGER NOT NULL, remote_mtime INTEGER NOT NULL,
  PRIMARY KEY (pair, rel)
) WITHOUT ROWID;
CREATE TABLE metrics (
  connection_id TEXT NOT NULL REFERENCES connections(id) ON DELETE CASCADE,
  ts INTEGER NOT NULL, sample TEXT NOT NULL,
  PRIMARY KEY (connection_id, ts)
) WITHOUT ROWID;
CREATE INDEX idx_metrics_ts ON metrics(ts);
CREATE TABLE workspace_layouts (key TEXT PRIMARY KEY, layout TEXT NOT NULL);
"#];

pub struct Db(Mutex<Sqlite>);

pub struct SyncBase {
    pub rel: String,
    pub size: u64,
    pub local_mtime: i64,
    pub remote_mtime: i64,
}

fn migrate(conn: &mut Sqlite) -> Result<()> {
    let version: usize = conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? as usize;
    if version > MIGRATIONS.len() {
        return Err(AppError::new(ErrorKind::Database, "This database was created by a newer version of BakuSSH"));
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

const CONN_COLS: &str = "id,name,host,port,username,auth_type,key_path,group_id,favorite,jump_id,keepalive_secs,timeout_secs,auto_reconnect,notes,last_connected_at";

fn connection_row(r: &Row) -> rusqlite::Result<Connection> {
    Ok(Connection {
        id: r.get(0)?,
        name: r.get(1)?,
        host: r.get(2)?,
        port: r.get(3)?,
        username: r.get(4)?,
        auth_type: AuthType::parse(&r.get::<_, String>(5)?),
        key_path: r.get(6)?,
        group_id: r.get(7)?,
        favorite: r.get(8)?,
        jump_id: r.get(9)?,
        keepalive_secs: r.get(10)?,
        timeout_secs: r.get(11)?,
        auto_reconnect: r.get(12)?,
        notes: r.get(13)?,
        last_connected_at: r.get(14)?,
    })
}

fn tunnel_row(r: &Row) -> rusqlite::Result<Tunnel> {
    Ok(Tunnel {
        id: r.get(0)?,
        name: r.get(1)?,
        connection_id: r.get(2)?,
        kind: TunnelKind::parse(&r.get::<_, String>(3)?),
        bind_host: r.get(4)?,
        bind_port: r.get(5)?,
        target_host: r.get(6)?,
        target_port: r.get(7)?,
    })
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let db = Self::init(Sqlite::open(path)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(db)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Sqlite::open_in_memory()?)
    }

    fn init(mut conn: Sqlite) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
        migrate(&mut conn)?;
        Ok(Self(Mutex::new(conn)))
    }

    fn c(&self) -> MutexGuard<'_, Sqlite> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    // Preferences

    pub fn settings(&self) -> Settings {
        self.pref("settings")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
            .unwrap_or_default()
            .sanitized()
    }
    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        self.set_pref("settings", &serde_json::to_string(s)?)
    }
    pub fn pref(&self, key: &str) -> Result<Option<String>> {
        Ok(self.c().query_row("SELECT value FROM preferences WHERE key=?1", [key], |r| r.get(0)).optional()?)
    }
    pub fn set_pref(&self, key: &str, value: &str) -> Result<()> {
        self.c().execute(
            "INSERT INTO preferences(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [key, value],
        )?;
        Ok(())
    }
    pub fn layout(&self, key: &str) -> Result<Option<String>> {
        Ok(self.c().query_row("SELECT layout FROM workspace_layouts WHERE key=?1", [key], |r| r.get(0)).optional()?)
    }
    pub fn set_layout(&self, key: &str, layout: &str) -> Result<()> {
        self.c().execute(
            "INSERT INTO workspace_layouts(key,layout) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET layout=excluded.layout",
            [key, layout],
        )?;
        Ok(())
    }

    // Groups

    pub fn groups(&self) -> Result<Vec<Group>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id,name,parent_id FROM groups ORDER BY name COLLATE NOCASE")?;
        let rows = s.query_map([], |r| Ok(Group { id: r.get(0)?, name: r.get(1)?, parent_id: r.get(2)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn save_group(&self, mut g: Group) -> Result<Group> {
        g.name = g.name.trim().to_string();
        if g.id.is_empty() {
            g.id = new_id();
        }
        if g.parent_id.as_deref() == Some(&g.id) {
            return Err(AppError::validation("A folder cannot contain itself"));
        }
        self.c().execute(
            "INSERT INTO groups(id,name,parent_id) VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET name=excluded.name,parent_id=excluded.parent_id",
            params![g.id, g.name, g.parent_id],
        )?;
        Ok(g)
    }
    pub fn delete_group(&self, id: &str) -> Result<()> {
        self.c().execute("DELETE FROM groups WHERE id=?1", [id])?;
        Ok(())
    }

    // Connections

    pub fn connections(&self) -> Result<Vec<Connection>> {
        let c = self.c();
        let mut s =
            c.prepare(&format!("SELECT {CONN_COLS} FROM connections ORDER BY favorite DESC, name COLLATE NOCASE"))?;
        let rows = s.query_map([], connection_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn connection(&self, id: &str) -> Result<Connection> {
        Ok(self.c().query_row(&format!("SELECT {CONN_COLS} FROM connections WHERE id=?1"), [id], connection_row)?)
    }
    pub fn save_connection(&self, mut p: Connection) -> Result<Connection> {
        p.host = p.host.trim().to_string();
        p.username = p.username.trim().to_string();
        p.name = p.name.trim().to_string();
        if p.name.is_empty() {
            p.name = format!("{}@{}", p.username, p.host);
        }
        p.validate()?;
        if p.id.is_empty() {
            p.id = new_id();
        }
        self.check_jump_cycle(&p)?;
        self.c().execute(
            "INSERT INTO connections(id,name,host,port,username,auth_type,key_path,group_id,favorite,jump_id,keepalive_secs,timeout_secs,auto_reconnect,notes)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,host=excluded.host,port=excluded.port,username=excluded.username,
             auth_type=excluded.auth_type,key_path=excluded.key_path,group_id=excluded.group_id,favorite=excluded.favorite,
             jump_id=excluded.jump_id,keepalive_secs=excluded.keepalive_secs,timeout_secs=excluded.timeout_secs,
             auto_reconnect=excluded.auto_reconnect,notes=excluded.notes",
            params![
                p.id, p.name, p.host, p.port, p.username, p.auth_type.as_str(), p.key_path,
                p.group_id, p.favorite, p.jump_id, p.keepalive_secs, p.timeout_secs,
                p.auto_reconnect, p.notes
            ],
        )?;
        Ok(p)
    }
    fn check_jump_cycle(&self, p: &Connection) -> Result<()> {
        let mut next = p.jump_id.clone();
        for _ in 0..8 {
            let Some(id) = next else { return Ok(()) };
            if id == p.id {
                break;
            }
            next = self.connection(&id)?.jump_id;
        }
        Err(AppError::validation("The jump host chain loops or is longer than 8 hops"))
    }
    pub fn delete_connection(&self, id: &str) -> Result<()> {
        self.c().execute("DELETE FROM connections WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn add_history(&self, id: Option<&str>, label: &str, outcome: &str, detail: &str) -> Result<()> {
        let c = self.c();
        // Quick connections have no saved row, so the reference is stored only when it exists.
        c.execute(
            "INSERT INTO connection_history(connection_id,label,started_at,outcome,detail)
             VALUES((SELECT id FROM connections WHERE id=?1),?2,?3,?4,?5)",
            params![id, label, now(), outcome, detail],
        )?;
        if outcome == "connected" {
            c.execute("UPDATE connections SET last_connected_at=?2 WHERE id=?1", params![id, now()])?;
        }
        c.execute("DELETE FROM connection_history WHERE id <= (SELECT max(id) FROM connection_history) - 500", [])?;
        Ok(())
    }
    pub fn history(&self) -> Result<Vec<HistoryEntry>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id,connection_id,label,started_at,outcome,detail FROM connection_history ORDER BY id DESC LIMIT 100")?;
        let rows = s.query_map([], |r| {
            Ok(HistoryEntry {
                id: r.get(0)?,
                connection_id: r.get(1)?,
                label: r.get(2)?,
                started_at: r.get(3)?,
                outcome: r.get(4)?,
                detail: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn clear_history(&self) -> Result<()> {
        self.c().execute("DELETE FROM connection_history", [])?;
        Ok(())
    }

    // Known host metadata

    pub fn touch_known_host(&self, host: &str, port: u16, key_type: &str, fingerprint: &str) -> Result<()> {
        self.c().execute(
            "INSERT INTO known_hosts VALUES(?1,?2,?3,?4,?5,?5) ON CONFLICT DO UPDATE SET
             fingerprint=excluded.fingerprint,last_seen_at=excluded.last_seen_at",
            params![host, port, key_type, fingerprint, now()],
        )?;
        Ok(())
    }
    pub fn known_hosts(&self) -> Result<Vec<KnownHostMeta>> {
        let c = self.c();
        let mut s = c.prepare(
            "SELECT host,port,key_type,fingerprint,added_at,last_seen_at FROM known_hosts ORDER BY host,port",
        )?;
        let rows = s.query_map([], |r| {
            Ok(KnownHostMeta {
                host: r.get(0)?,
                port: r.get(1)?,
                key_type: r.get(2)?,
                fingerprint: r.get(3)?,
                added_at: r.get(4)?,
                last_seen_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn forget_known_host(&self, host: &str, port: u16) -> Result<()> {
        self.c().execute("DELETE FROM known_hosts WHERE host=?1 AND port=?2", params![host, port])?;
        Ok(())
    }

    // Snippets

    pub fn snippets(&self) -> Result<Vec<Snippet>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id,name,category,command,description,favorite FROM snippets ORDER BY favorite DESC, category COLLATE NOCASE, name COLLATE NOCASE")?;
        let rows = s.query_map([], |r| {
            Ok(Snippet {
                id: r.get(0)?,
                name: r.get(1)?,
                category: r.get(2)?,
                command: r.get(3)?,
                description: r.get(4)?,
                favorite: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn save_snippet(&self, mut p: Snippet) -> Result<Snippet> {
        if p.name.trim().is_empty() || p.command.trim().is_empty() {
            return Err(AppError::validation("A snippet needs a name and a command"));
        }
        if p.category.trim().is_empty() {
            p.category = "General".into();
        }
        if p.id.is_empty() {
            p.id = new_id();
        }
        self.c().execute(
            "INSERT INTO snippets VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET name=excluded.name,
             category=excluded.category,command=excluded.command,description=excluded.description,favorite=excluded.favorite",
            params![p.id, p.name.trim(), p.category.trim(), p.command, p.description, p.favorite],
        )?;
        Ok(p)
    }
    pub fn delete_snippet(&self, id: &str) -> Result<()> {
        self.c().execute("DELETE FROM snippets WHERE id=?1", [id])?;
        Ok(())
    }

    // Tunnels

    pub fn tunnels(&self) -> Result<Vec<Tunnel>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id,name,connection_id,kind,bind_host,bind_port,target_host,target_port FROM tunnels ORDER BY name COLLATE NOCASE")?;
        let rows = s.query_map([], tunnel_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn tunnel(&self, id: &str) -> Result<Tunnel> {
        Ok(self.c().query_row(
            "SELECT id,name,connection_id,kind,bind_host,bind_port,target_host,target_port FROM tunnels WHERE id=?1",
            [id],
            tunnel_row,
        )?)
    }
    pub fn save_tunnel(&self, mut t: Tunnel) -> Result<Tunnel> {
        t.validate()?;
        if t.id.is_empty() {
            t.id = new_id();
        }
        if t.name.trim().is_empty() {
            t.name = format!("{} {}", t.kind.as_str(), t.bind_port);
        }
        self.c().execute(
            "INSERT INTO tunnels VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(id) DO UPDATE SET name=excluded.name,
             connection_id=excluded.connection_id,kind=excluded.kind,bind_host=excluded.bind_host,bind_port=excluded.bind_port,
             target_host=excluded.target_host,target_port=excluded.target_port",
            params![t.id, t.name, t.connection_id, t.kind.as_str(), t.bind_host, t.bind_port, t.target_host, t.target_port],
        )?;
        Ok(t)
    }
    pub fn delete_tunnel(&self, id: &str) -> Result<()> {
        self.c().execute("DELETE FROM tunnels WHERE id=?1", [id])?;
        Ok(())
    }

    // Transfers

    pub fn add_transfer(&self, t: &TransferRecord) -> Result<()> {
        let c = self.c();
        c.execute(
            "INSERT OR REPLACE INTO transfer_history VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                t.id,
                t.kind,
                t.source,
                t.destination,
                t.bytes,
                t.files,
                t.status,
                t.error,
                t.started_at,
                t.finished_at
            ],
        )?;
        c.execute(
            "DELETE FROM transfer_history WHERE id NOT IN (SELECT id FROM transfer_history ORDER BY finished_at DESC LIMIT 1000)",
            [],
        )?;
        Ok(())
    }
    pub fn transfers(&self) -> Result<Vec<TransferRecord>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id,kind,source,destination,bytes,files,status,error,started_at,finished_at FROM transfer_history ORDER BY finished_at DESC LIMIT 200")?;
        let rows = s.query_map([], |r| {
            Ok(TransferRecord {
                id: r.get(0)?,
                kind: r.get(1)?,
                source: r.get(2)?,
                destination: r.get(3)?,
                bytes: r.get(4)?,
                files: r.get(5)?,
                status: r.get(6)?,
                error: r.get(7)?,
                started_at: r.get(8)?,
                finished_at: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn clear_transfers(&self) -> Result<()> {
        self.c().execute("DELETE FROM transfer_history", [])?;
        Ok(())
    }

    // Synchronization

    pub fn sync_profiles(&self) -> Result<Vec<SyncProfile>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id,name,connection_id,local_path,remote_path,options FROM sync_profiles ORDER BY name COLLATE NOCASE")?;
        let rows = s.query_map([], |r| {
            Ok(SyncProfile {
                id: r.get(0)?,
                name: r.get(1)?,
                connection_id: r.get(2)?,
                local_path: r.get(3)?,
                remote_path: r.get(4)?,
                options: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn save_sync_profile(&self, mut p: SyncProfile) -> Result<SyncProfile> {
        if p.name.trim().is_empty() || p.local_path.is_empty() || p.remote_path.is_empty() {
            return Err(AppError::validation("A sync profile needs a name and both folders"));
        }
        if p.id.is_empty() {
            p.id = new_id();
        }
        self.c().execute(
            "INSERT INTO sync_profiles VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET name=excluded.name,
             connection_id=excluded.connection_id,local_path=excluded.local_path,remote_path=excluded.remote_path,options=excluded.options",
            params![p.id, p.name.trim(), p.connection_id, p.local_path, p.remote_path, serde_json::to_string(&p.options)?],
        )?;
        Ok(p)
    }
    pub fn delete_sync_profile(&self, id: &str) -> Result<()> {
        self.c().execute("DELETE FROM sync_profiles WHERE id=?1", [id])?;
        Ok(())
    }
    pub fn sync_base(&self, pair: &str) -> Result<Vec<SyncBase>> {
        let c = self.c();
        let mut s = c.prepare("SELECT rel,size,local_mtime,remote_mtime FROM sync_state WHERE pair=?1")?;
        let rows = s.query_map([pair], |r| {
            Ok(SyncBase {
                rel: r.get(0)?,
                size: r.get::<_, i64>(1)? as u64,
                local_mtime: r.get(2)?,
                remote_mtime: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn update_sync_base(&self, pair: &str, upsert: &[SyncBase], remove: &[String]) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        {
            let mut ins = tx.prepare("INSERT OR REPLACE INTO sync_state VALUES(?1,?2,?3,?4,?5)")?;
            for b in upsert {
                ins.execute(params![pair, b.rel, b.size as i64, b.local_mtime, b.remote_mtime])?;
            }
            let mut del = tx.prepare("DELETE FROM sync_state WHERE pair=?1 AND rel=?2")?;
            for r in remove {
                del.execute(params![pair, r])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // Monitoring history

    pub fn add_metric(&self, connection_id: &str, ts: i64, sample: &str) -> Result<()> {
        self.c().execute(
            "INSERT OR REPLACE INTO metrics SELECT id,?2,?3 FROM connections WHERE id=?1",
            params![connection_id, ts, sample],
        )?;
        Ok(())
    }
    pub fn metrics(&self, connection_id: &str, since: i64, max: usize) -> Result<Vec<String>> {
        let c = self.c();
        let total: i64 = c.query_row(
            "SELECT count(*) FROM metrics WHERE connection_id=?1 AND ts>=?2",
            params![connection_id, since],
            |r| r.get(0),
        )?;
        let step = (total / max.max(1) as i64).max(1);
        let mut s = c.prepare(
            "SELECT sample FROM (SELECT sample, ts, row_number() OVER (ORDER BY ts) n FROM metrics
             WHERE connection_id=?1 AND ts>=?2) WHERE n % ?3 = 0 ORDER BY ts",
        )?;
        let rows = s.query_map(params![connection_id, since, step], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn prune_metrics(&self, retention_days: u32) -> Result<usize> {
        Ok(self.c().execute("DELETE FROM metrics WHERE ts < ?1", [now() - i64::from(retention_days) * 86_400])?)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn sample(name: &str) -> Connection {
        Connection {
            id: String::new(),
            name: name.into(),
            host: "example.com".into(),
            port: 22,
            username: "root".into(),
            auth_type: AuthType::Password,
            key_path: None,
            group_id: None,
            favorite: false,
            jump_id: None,
            keepalive_secs: None,
            timeout_secs: None,
            auto_reconnect: false,
            notes: String::new(),
            last_connected_at: None,
        }
    }

    #[test]
    fn migrations_are_idempotent_and_versioned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        let id = {
            let db = Db::open(&path).unwrap();
            db.save_connection(sample("one")).unwrap().id
        };
        let db = Db::open(&path).unwrap();
        assert_eq!(db.connection(&id).unwrap().name, "one");
        let v: i64 = db.c().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
        db.c().pragma_update(None, "user_version", 999).unwrap();
        drop(db);
        assert!(Db::open(&path).is_err(), "a newer schema must be refused");
    }

    #[test]
    fn no_column_can_hold_a_credential() {
        let db = Db::in_memory().unwrap();
        let sql: String = db.c().query_row("SELECT group_concat(sql) FROM sqlite_master", [], |r| r.get(0)).unwrap();
        for word in ["secret", "passphrase", "password TEXT", "private_key"] {
            assert!(!sql.contains(word), "schema mentions {word}");
        }
    }

    #[test]
    fn constraints_and_cascades() {
        let db = Db::in_memory().unwrap();
        let mut bad = sample("bad");
        bad.host = "a;b".into();
        assert!(db.save_connection(bad).is_err());

        let a = db.save_connection(sample("a")).unwrap();
        let mut b = sample("b");
        b.jump_id = Some(a.id.clone());
        let b = db.save_connection(b).unwrap();
        let mut a2 = a.clone();
        a2.jump_id = Some(b.id.clone());
        assert!(db.save_connection(a2).is_err(), "jump cycles are rejected");

        db.save_tunnel(Tunnel {
            id: String::new(),
            name: String::new(),
            connection_id: a.id.clone(),
            kind: TunnelKind::Dynamic,
            bind_host: "127.0.0.1".into(),
            bind_port: 1080,
            target_host: String::new(),
            target_port: 0,
        })
        .unwrap();
        db.delete_connection(&a.id).unwrap();
        assert!(db.tunnels().unwrap().is_empty());
        assert_eq!(db.connection(&b.id).unwrap().jump_id, None);
    }

    #[test]
    fn metrics_retention_and_downsampling() {
        let db = Db::in_memory().unwrap();
        let c = db.save_connection(sample("m")).unwrap();
        for i in 0..100 {
            db.add_metric(&c.id, now() - i, "{}").unwrap();
        }
        db.add_metric(&c.id, now() - 30 * 86_400, "{}").unwrap();
        db.add_metric("quick-connect", now(), "{}").unwrap();
        assert_eq!(db.prune_metrics(7).unwrap(), 1);
        assert!(db.metrics(&c.id, 0, 10).unwrap().len() <= 10);
    }
}
