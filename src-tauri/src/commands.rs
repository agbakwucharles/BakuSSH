//! The complete set of functions the UI can call. Each one validates its input and delegates.

use crate::{
    app::App,
    containers::{self, Container, Engine, EngineInfo},
    error::{AppError, ErrorKind, Result},
    events::PromptReply,
    external_edit::EditView,
    fs::{Entry, Fs, Kind, SearchResult, base_name, guard_destructive, search, validate_name},
    logs::Source,
    models::*,
    monitor::Sample,
    pm2, process,
    secrets::SecretKind,
    services,
    settings::Settings,
    snippets::{self, RunResult},
    ssh::{Cmd, config_import, known_hosts::KnownHost, session::SessionInfo},
    sync::{Plan, Report, Resolution},
    transfer::{JobView, Spec, free_name},
    tunnels::TunnelView,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};
use tauri::{
    AppHandle, State,
    ipc::{Channel, InvokeResponseBody},
};
use tauri_plugin_dialog::DialogExt;
use tokio_util::sync::CancellationToken;

type S<'a> = State<'a, App>;

// Application

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    version: &'static str,
    platform: &'static str,
    data_dir: String,
    log_dir: String,
    username: String,
}

#[tauri::command(async)]
pub fn app_info(app: S) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        platform: std::env::consts::OS,
        data_dir: app.data_dir.display().to_string(),
        log_dir: app.log_dir.display().to_string(),
        username: std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default(),
    }
}

#[tauri::command(async)]
pub fn settings_get(app: S) -> Settings {
    app.core.db.settings()
}

#[tauri::command(async)]
pub fn settings_set(app: S, settings: Settings) -> Result<Settings> {
    let s = settings.sanitized();
    app.core.db.save_settings(&s)?;
    crate::logging::set_level(&s.log_level);
    app.core.db.prune_metrics(s.monitor_retention_days)?;
    app.transfers.pump();
    Ok(s)
}

#[tauri::command(async)]
pub fn layout_get(app: S, key: String) -> Result<Option<String>> {
    app.core.db.layout(&key)
}

#[tauri::command(async)]
pub fn layout_set(app: S, key: String, layout: String) -> Result<()> {
    if key.len() > 64 || layout.len() > 256 * 1024 {
        return Err(AppError::validation("The layout is too large"));
    }
    app.core.db.set_layout(&key, &layout)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigFile {
    format: String,
    version: u32,
    settings: Settings,
    #[serde(default)]
    snippets: Vec<Snippet>,
    #[serde(default)]
    groups: Vec<Group>,
    #[serde(default)]
    connections: Vec<Connection>,
}

/// The system dialog picks the path, so the UI never supplies one for writing.
async fn save_dialog(handle: &AppHandle, name: &str) -> Result<Option<std::path::PathBuf>> {
    let dialog = handle.dialog().file().set_file_name(name);
    let path = tokio::task::spawn_blocking(move || dialog.blocking_save_file())
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    path.map(|p| p.into_path().map_err(|e| AppError::validation(e.to_string()))).transpose()
}

#[tauri::command]
pub async fn config_export(app: S<'_>, handle: AppHandle, include_connections: bool) -> Result<bool> {
    let db = &app.core.db;
    let mut file = ConfigFile {
        format: "bakussh-config".into(),
        version: 1,
        settings: db.settings(),
        snippets: db.snippets()?,
        groups: vec![],
        connections: vec![],
    };
    if include_connections {
        file.groups = db.groups()?;
        file.connections = db.connections()?;
    }
    let text = serde_json::to_string_pretty(&file)?;
    let Some(path) = save_dialog(&handle, "bakussh-config.json").await? else { return Ok(false) };
    tokio::fs::write(path, text).await?;
    Ok(true)
}

/// Programs the app starts are never taken from a file, which may come from someone else.
fn imported_settings(file: Settings, current: &Settings) -> Settings {
    Settings {
        external_editor: current.external_editor.clone(),
        default_shell: current.default_shell.clone(),
        ..file.sanitized()
    }
}

#[tauri::command]
pub async fn config_import(app: S<'_>, path: String) -> Result<String> {
    let text = tokio::fs::read_to_string(&path).await?;
    if text.len() > 10 * 1024 * 1024 {
        return Err(AppError::validation("This file is too large"));
    }
    let file: ConfigFile = serde_json::from_str(&text)
        .map_err(|e| AppError::validation(format!("This is not a BakuSSH configuration file: {e}")))?;
    if file.format != "bakussh-config" || file.version != 1 {
        return Err(AppError::validation("This configuration version is not supported"));
    }
    let db = &app.core.db;
    db.save_settings(&imported_settings(file.settings, &db.settings()))?;
    // Parents may come after children in the file, so links are added in a second pass.
    for g in &file.groups {
        db.save_group(Group { parent_id: None, ..g.clone() })?;
    }
    for g in &file.groups {
        db.save_group(g.clone())?;
    }
    for c in &file.connections {
        detach_secrets(&app, c)?;
        db.save_connection(Connection { jump_id: None, ..c.clone() })?;
    }
    for c in &file.connections {
        db.save_connection(c.clone())?;
    }
    for s in &file.snippets {
        db.save_snippet(s.clone())?;
    }
    Ok(format!("Imported settings, {} snippets and {} connections", file.snippets.len(), file.connections.len()))
}

// Connections

#[tauri::command(async)]
pub fn conn_list(app: S) -> Result<Vec<Connection>> {
    app.core.db.connections()
}
#[tauri::command(async)]
pub fn conn_save(app: S, connection: Connection) -> Result<Connection> {
    // Without a credential store nothing can be saved in it, so editing must still work there.
    if let Err(e) = detach_secrets(&app, &connection) {
        app.core.notice("warning", &format!("A password saved for the previous address could not be removed. {e}"));
    }
    app.core.db.save_connection(connection)
}
fn same_destination(a: &Connection, b: &Connection) -> bool {
    a.host.trim() == b.host.trim() && a.port == b.port && a.username.trim() == b.username.trim()
}
/// Forget saved credentials when a connection starts pointing somewhere else, so a password is
/// never offered to a different server.
fn detach_secrets(app: &App, new: &Connection) -> Result<()> {
    match app.core.db.connection(&new.id) {
        Ok(old) if !same_destination(&old, new) => forget_secrets(app, &old.id),
        _ => Ok(()),
    }
}
#[tauri::command(async)]
pub fn conn_duplicate(app: S, id: String) -> Result<Connection> {
    let c = app.core.db.connection(&id)?;
    app.core.db.save_connection(Connection {
        id: String::new(),
        name: format!("{} copy", c.name),
        favorite: false,
        last_connected_at: None,
        ..c
    })
}
fn forget_secrets(app: &App, id: &str) -> Result<()> {
    app.core.secrets.delete(id, SecretKind::Password)?;
    app.core.secrets.delete(id, SecretKind::Passphrase)
}
#[tauri::command(async)]
pub fn conn_delete(app: S, id: String) -> Result<()> {
    if let Err(e) = forget_secrets(&app, &id) {
        app.core.notice("warning", &format!("The connection was deleted, but its saved password may remain. {e}"));
    }
    app.sessions.forget(&id);
    app.core.db.delete_connection(&id)
}
#[tauri::command(async)]
pub fn credentials_forget(app: S, id: String) -> Result<()> {
    forget_secrets(&app, &id)
}
#[tauri::command(async)]
pub fn group_list(app: S) -> Result<Vec<Group>> {
    app.core.db.groups()
}
#[tauri::command(async)]
pub fn group_save(app: S, group: Group) -> Result<Group> {
    app.core.db.save_group(group)
}
#[tauri::command(async)]
pub fn group_delete(app: S, id: String) -> Result<()> {
    app.core.db.delete_group(&id)
}
#[tauri::command(async)]
pub fn history_list(app: S) -> Result<Vec<HistoryEntry>> {
    app.core.db.history()
}
#[tauri::command(async)]
pub fn history_clear(app: S) -> Result<()> {
    app.core.db.clear_history()
}

#[tauri::command(async)]
pub fn ssh_config_read(path: Option<String>) -> Result<config_import::ImportResult> {
    let path = crate::ssh::auth::expand_home(path.as_deref().unwrap_or("~/.ssh/config"));
    let text = std::fs::read_to_string(&path)
        .map_err(|e| AppError::new(ErrorKind::NotFound, format!("Could not read {}: {e}", path.display())))?;
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "root".into());
    Ok(config_import::parse(&text, path.parent().unwrap_or(&path), &user))
}

#[tauri::command(async)]
pub fn ssh_config_import(app: S, path: Option<String>, aliases: Vec<String>) -> Result<usize> {
    let parsed = ssh_config_read(path)?;
    let db = &app.core.db;
    let mut ids: HashMap<String, String> = db.connections()?.into_iter().map(|c| (c.name, c.id)).collect();
    let chosen: Vec<_> = parsed.hosts.iter().filter(|h| aliases.contains(&h.alias)).collect();
    let mut saved = Vec::new();
    for h in &chosen {
        let c = db.save_connection(h.connection.clone())?;
        ids.insert(h.alias.clone(), c.id.clone());
        saved.push((c, h.jump.clone()));
    }
    let count = saved.len();
    for (c, jump) in saved {
        let Some(jump) = jump else { continue };
        match ids.get(&jump) {
            Some(id) => {
                db.save_connection(Connection { jump_id: Some(id.clone()), ..c })?;
            }
            None => {
                app.core.notice("warning", &format!("{}: import its jump host \"{jump}\" too, then select it", c.name))
            }
        }
    }
    Ok(count)
}

#[tauri::command(async)]
pub fn known_hosts_list(app: S) -> Vec<KnownHost> {
    app.core.known_hosts.list()
}
#[tauri::command(async)]
pub fn known_hosts_remove(app: S, host: String) -> Result<()> {
    app.core.known_hosts.remove(&host)?;
    let (name, port) = match host.strip_prefix('[').and_then(|h| h.rsplit_once("]:")) {
        Some((h, p)) => (h.to_string(), p.parse().unwrap_or(22)),
        None => (host, 22),
    };
    app.core.db.forget_known_host(&name, port)
}

// Sessions

#[tauri::command(async)]
pub fn session_connect(app: S, id: String) -> Result<SessionInfo> {
    let profile = app.core.db.connection(&id)?;
    Ok(app.sessions.connect(profile)?.info())
}
#[tauri::command(async)]
pub fn session_quick(app: S, connection: Connection) -> Result<SessionInfo> {
    Ok(app.sessions.connect(Connection { id: String::new(), ..connection })?.info())
}
#[tauri::command(async)]
pub fn session_reconnect(app: S, id: String) -> Result<SessionInfo> {
    Ok(app.sessions.reconnect(&id)?.info())
}
#[tauri::command(async)]
pub fn session_disconnect(app: S, id: String) {
    app.sessions.disconnect(&id);
}
#[tauri::command(async)]
pub fn session_forget(app: S, id: String) {
    app.sessions.forget(&id);
}
#[tauri::command(async)]
pub fn session_list(app: S) -> Vec<SessionInfo> {
    app.sessions.list()
}
#[tauri::command(async)]
pub fn prompt_answer(app: S, id: String, reply: PromptReply) -> Result<()> {
    app.prompts.answer(&id, reply)
}

// Terminals

#[tauri::command]
pub async fn term_open(
    app: S<'_>,
    session: Option<String>,
    cols: u16,
    rows: u16,
    output: Channel<InvokeResponseBody>,
) -> Result<String> {
    let send = Arc::new(move |data: Vec<u8>| output.send(InvokeResponseBody::Raw(data)).is_ok());
    match session {
        Some(id) => app.terminals.open_remote(&id, cols, rows, send).await,
        None => app.terminals.open_local(cols, rows, send),
    }
}
#[tauri::command]
pub async fn term_write(app: S<'_>, id: String, data: String) -> Result<()> {
    app.terminals.write(&id, data.into_bytes()).await
}
#[tauri::command]
pub async fn term_resize(app: S<'_>, id: String, cols: u16, rows: u16) -> Result<()> {
    app.terminals.resize(&id, cols, rows).await
}
#[tauri::command(async)]
pub fn term_ack(app: S, id: String, bytes: usize) {
    app.terminals.ack(&id, bytes);
}
#[tauri::command(async)]
pub fn term_close(app: S, id: String) {
    app.terminals.close(&id);
}

// Files. `session: None` means this computer.

async fn open_fs(app: &App, session: &Option<String>) -> Result<Fs> {
    match session {
        None => Ok(Fs::Local),
        Some(id) => Ok(Fs::Remote(app.sessions.get(id)?.sftp().await?)),
    }
}

#[derive(Serialize)]
pub struct Listing {
    path: String,
    entries: Vec<Entry>,
}

#[tauri::command]
pub async fn fs_list(app: S<'_>, session: Option<String>, path: Option<String>) -> Result<Listing> {
    let read = |fs: Fs, path: Option<String>| async move {
        let path = match path.filter(|p| !p.is_empty()) {
            Some(p) => fs.canonicalize(&p).await?,
            None => fs.home().await?,
        };
        let entries = fs.list(&path).await?;
        Ok::<_, AppError>(Listing { path, entries })
    };
    let mut result = read(open_fs(&app, &session).await?, path.clone()).await;
    // The SFTP subsystem can end on its own while the connection stays up. Reopen it once.
    if let (Err(e), Some(id)) = (&result, &session)
        && e.message.starts_with("SFTP error")
    {
        app.sessions.get(id)?.reset_sftp().await;
        result = read(open_fs(&app, &session).await?, path).await;
    }
    let mut listing = result?;
    if let Some(id) = &session {
        let names = app.names(id).await;
        for e in &mut listing.entries {
            e.owner = e.uid.and_then(|u| names.0.get(&u).cloned());
            e.group = e.gid.and_then(|g| names.1.get(&g).cloned());
        }
    }
    Ok(listing)
}

#[tauri::command]
pub async fn fs_create(app: S<'_>, session: Option<String>, dir: String, name: String, folder: bool) -> Result<()> {
    validate_name(&name)?;
    let fs = open_fs(&app, &session).await?;
    let path = fs.join(&dir, &name);
    if folder { fs.mkdir(&path).await } else { fs.create_file(&path).await }
}

#[tauri::command]
pub async fn fs_rename(app: S<'_>, session: Option<String>, path: String, name: String) -> Result<()> {
    validate_name(&name)?;
    let fs = open_fs(&app, &session).await?;
    let to = fs.join(&fs.parent(&path), &name);
    fs.rename(&path, &to).await
}

#[tauri::command]
pub async fn fs_delete(app: S<'_>, session: Option<String>, paths: Vec<String>, confirmed: bool) -> Result<u64> {
    if !confirmed {
        return Err(AppError::validation("Deleting needs confirmation"));
    }
    for p in &paths {
        guard_destructive(p)?;
    }
    let fs = open_fs(&app, &session).await?;
    let cancel = CancellationToken::new();
    let mut n = 0;
    for p in &paths {
        n += fs.remove_tree(p, &cancel).await.map_err(|e| AppError::new(e.kind, format!("{p}: {}", e.message)))?;
    }
    Ok(n)
}

#[tauri::command]
pub async fn fs_chmod(app: S<'_>, session: Option<String>, paths: Vec<String>, mode: u32) -> Result<()> {
    let fs = open_fs(&app, &session).await?;
    for p in &paths {
        fs.chmod(p, mode).await?;
    }
    Ok(())
}

/// Copy or move within one server without sending the data through this computer.
#[tauri::command]
pub async fn fs_relocate(
    app: S<'_>,
    session: Option<String>,
    paths: Vec<String>,
    dir: String,
    copy: bool,
) -> Result<()> {
    let fs = open_fs(&app, &session).await?;
    let sep = if fs.is_local() { std::path::MAIN_SEPARATOR } else { '/' };
    for p in &paths {
        guard_destructive(p)?;
        if dir == *p || dir.starts_with(&format!("{p}{sep}")) {
            return Err(AppError::validation("A folder cannot be placed inside itself"));
        }
        let mut to = fs.join(&dir, &base_name(p));
        if copy {
            if fs.lstat_opt(&to).await?.is_some() {
                to = free_name(&fs, &to).await?;
            }
            match &session {
                Some(id) => {
                    let cmd = Cmd::new("cp").lit("-Rp").lit("--").arg(p)?.arg(&to)?;
                    let limits = crate::ssh::exec::Limits { time: std::time::Duration::from_secs(3600), bytes: 65536 };
                    app.sessions.get(id)?.exec_with(cmd.as_str(), None, limits).await?.check()?;
                }
                None => copy_local(p, &to).await?,
            }
            continue;
        }
        if to == *p {
            continue;
        }
        if let Err(e) = fs.rename(p, &to).await {
            // SFTP cannot rename across filesystems; `mv` can.
            match &session {
                Some(id) if e.kind == ErrorKind::Remote => {
                    let cmd = Cmd::new("mv").lit("-n").lit("--").arg(p)?.arg(&to)?;
                    app.sessions.get(id)?.exec(&cmd).await?.check()?;
                }
                _ => return Err(e),
            }
        }
    }
    Ok(())
}

async fn copy_local(from: &str, to: &str) -> Result<()> {
    use crate::transfer::{CopyJob, Policy, copy_file};
    let (fs, cancel, done) = (Fs::Local, CancellationToken::new(), Default::default());
    let file = |src: Entry, dst: String| {
        let (fs, cancel, done) = (&fs, &cancel, &done);
        async move {
            match (&src.kind, &src.link_target) {
                (Kind::Symlink, Some(t)) => fs.symlink(&dst, t).await,
                (Kind::File, _) => {
                    let job = CopyJob {
                        src_fs: fs,
                        src: &src,
                        dst_fs: fs,
                        dst: &dst,
                        origin: "",
                        policy: Policy::Fail,
                        done,
                        cancel,
                    };
                    copy_file(job).await.map(|_| ())
                }
                _ => Ok(()),
            }
        }
    };
    let src = fs.lstat(from).await?;
    if src.kind != Kind::Dir {
        return file(src, to.into()).await;
    }
    let items = crate::fs::walk(&fs, from, None, &cancel).await?;
    fs.mkdir(to).await?;
    for i in items {
        let dst = fs.join(to, &i.rel);
        if i.entry.kind == Kind::Dir { fs.mkdir(&dst).await? } else { file(i.entry, dst).await? }
    }
    Ok(())
}

#[tauri::command]
pub async fn fs_search(app: S<'_>, session: Option<String>, path: String, query: String) -> Result<SearchResult> {
    if query.trim().is_empty() {
        return Err(AppError::validation("Enter a name to search for"));
    }
    let fs = open_fs(&app, &session).await?;
    // A new search replaces the previous one.
    let cancel = CancellationToken::new();
    std::mem::replace(&mut *app.search.lock().unwrap(), cancel.clone()).cancel();
    search(&fs, &path, query.trim(), &cancel).await
}
#[tauri::command(async)]
pub fn fs_search_cancel(app: S) {
    app.search.lock().unwrap().cancel();
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileContent {
    /// text | image | binary
    kind: &'static str,
    text: Option<String>,
    data_url: Option<String>,
    truncated: bool,
    size: u64,
    mtime: Option<i64>,
}

#[tauri::command]
pub async fn fs_read(app: S<'_>, session: Option<String>, path: String, full: bool) -> Result<FileContent> {
    let fs = open_fs(&app, &session).await?;
    let meta = fs.stat(&path).await?;
    let mime = match path.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        _ => None,
    };
    let mut out = FileContent {
        kind: "binary",
        text: None,
        data_url: None,
        truncated: false,
        size: meta.size,
        mtime: meta.mtime,
    };
    if let (Some(mime), false) = (mime, full) {
        if meta.size <= 8 * 1024 * 1024 {
            let (data, _) = fs.read_limited(&path, 8 * 1024 * 1024).await?;
            out.kind = "image";
            out.data_url = Some(format!("data:{mime};base64,{}", base64::prelude::BASE64_STANDARD.encode(data)));
        }
        return Ok(out);
    }
    // Editing needs the whole file; a preview only needs the start.
    let limit = if full { 2 * 1024 * 1024 } else { 256 * 1024 };
    let (mut data, more) = fs.read_limited(&path, limit).await?;
    if full && more {
        return Err(AppError::validation("This file is larger than 2 MB. Use an external editor instead."));
    }
    if more {
        // Do not cut a multi-byte character in half.
        while data.last().is_some_and(|b| b & 0xC0 == 0x80) {
            data.pop();
        }
        data.pop();
    }
    if !data.contains(&0)
        && let Ok(text) = String::from_utf8(data)
    {
        out.kind = "text";
        out.text = Some(text);
        out.truncated = more;
    }
    Ok(out)
}

#[tauri::command]
pub async fn fs_write(
    app: S<'_>,
    session: Option<String>,
    path: String,
    text: String,
    expected_mtime: Option<i64>,
    expected_size: u64,
    force: bool,
) -> Result<Entry> {
    let fs = open_fs(&app, &session).await?;
    if !force {
        let now = fs.stat(&path).await?;
        if (now.mtime, now.size) != (expected_mtime, expected_size) {
            return Err(AppError::new(
                ErrorKind::Conflict,
                "This file was changed by someone else after you opened it",
            ));
        }
    }
    fs.write_all(&path, text.as_bytes()).await
}

#[tauri::command]
pub async fn edit_open(app: S<'_>, session: String, path: String) -> Result<String> {
    app.edits.open(&session, &path).await
}
#[tauri::command]
pub async fn edit_upload(app: S<'_>, id: String, force: bool) -> Result<()> {
    app.edits.upload(&id, force).await
}
#[tauri::command(async)]
pub fn edit_close(app: S, id: String) {
    app.edits.close(&id);
}
#[tauri::command(async)]
pub fn edit_list(app: S) -> Vec<EditView> {
    app.edits.list()
}

// Transfers

#[tauri::command]
pub async fn xfer_conflicts(app: S<'_>, specs: Vec<Spec>) -> Result<Vec<String>> {
    app.transfers.conflicts(&specs).await
}
#[tauri::command(async)]
pub fn xfer_enqueue(app: S, specs: Vec<Spec>) -> Result<Vec<String>> {
    app.transfers.enqueue(specs)
}
#[tauri::command(async)]
pub fn xfer_list(app: S) -> Vec<JobView> {
    app.transfers.list()
}
#[tauri::command(async)]
pub fn xfer_cancel(app: S, id: String) -> Result<()> {
    app.transfers.cancel(&id)
}
#[tauri::command(async)]
pub fn xfer_retry(app: S, id: String) -> Result<()> {
    app.transfers.retry(&id)
}
#[tauri::command(async)]
pub fn xfer_clear(app: S) -> Vec<JobView> {
    app.transfers.clear_finished();
    app.transfers.list()
}
#[tauri::command(async)]
pub fn xfer_history(app: S) -> Result<Vec<TransferRecord>> {
    app.core.db.transfers()
}
#[tauri::command(async)]
pub fn xfer_history_clear(app: S) -> Result<()> {
    app.core.db.clear_transfers()
}

// Synchronization

#[tauri::command(async)]
pub fn sync_profiles(app: S) -> Result<Vec<SyncProfile>> {
    app.core.db.sync_profiles()
}
#[tauri::command(async)]
pub fn sync_profile_save(app: S, profile: SyncProfile) -> Result<SyncProfile> {
    app.core.db.save_sync_profile(profile)
}
#[tauri::command(async)]
pub fn sync_profile_delete(app: S, id: String) -> Result<()> {
    app.core.db.delete_sync_profile(&id)
}
#[tauri::command]
pub async fn sync_compare(
    app: S<'_>,
    task: String,
    session: String,
    local: String,
    remote: String,
    options: crate::sync::SyncOptions,
) -> Result<Plan> {
    app.sync.compare(&task, &session, &local, &remote, &options).await
}
#[tauri::command]
pub async fn sync_execute(
    app: S<'_>,
    plan: String,
    resolutions: HashMap<String, Resolution>,
    confirm_deletes: bool,
) -> Result<Report> {
    app.sync.execute(&plan, &resolutions, confirm_deletes).await
}
#[tauri::command(async)]
pub fn sync_cancel(app: S, id: String) {
    app.sync.cancel(&id);
}

// Monitoring and administration

#[tauri::command(async)]
pub fn monitor_start(app: S, session: String) -> Result<Vec<Sample>> {
    app.monitor.start(&session)?;
    Ok(app.monitor.history(&session))
}
#[tauri::command(async)]
pub fn monitor_stop(app: S, session: String) {
    app.monitor.stop(&session);
}
#[tauri::command(async)]
pub fn monitor_stored(app: S, connection: String, hours: u32) -> Result<Vec<Value>> {
    let since = now() - i64::from(hours.min(24 * 365)) * 3600;
    let rows = app.core.db.metrics(&connection, since, 600)?;
    Ok(rows.iter().filter_map(|r| serde_json::from_str(r).ok()).collect())
}
#[tauri::command]
pub async fn proc_list(app: S<'_>, session: String) -> Result<Vec<process::Process>> {
    process::list(&*app.sessions.get(&session)?, &app.processes).await
}
#[tauri::command]
pub async fn proc_signal(app: S<'_>, session: String, pid: u32, signal: String, elevate: bool) -> Result<()> {
    let cmd = process::kill_cmd(pid, &signal)?;
    app.sessions.get(&session)?.exec_admin(cmd, elevate).await.map(|_| ())
}
#[tauri::command]
pub async fn svc_list(app: S<'_>, session: String) -> Result<Vec<services::Service>> {
    services::list(&*app.sessions.get(&session)?).await
}
#[tauri::command]
pub async fn svc_details(
    app: S<'_>,
    session: String,
    unit: String,
) -> Result<std::collections::BTreeMap<String, String>> {
    services::details(&*app.sessions.get(&session)?, &unit).await
}
#[tauri::command]
pub async fn svc_action(app: S<'_>, session: String, unit: String, action: String, elevate: bool) -> Result<()> {
    let cmd = services::action_cmd(&unit, &action)?;
    app.sessions.get(&session)?.exec_admin(cmd, elevate).await.map(|_| ())
}
#[tauri::command]
pub async fn ctr_detect(app: S<'_>, session: String, elevate: bool) -> Result<Vec<EngineInfo>> {
    containers::detect(&*app.sessions.get(&session)?, elevate).await
}
#[tauri::command]
pub async fn ctr_list(app: S<'_>, session: String, engine: Engine, elevate: bool) -> Result<Vec<Container>> {
    containers::list(&*app.sessions.get(&session)?, engine, elevate).await
}
#[tauri::command]
pub async fn ctr_resources(
    app: S<'_>,
    session: String,
    engine: Engine,
    kind: String,
    elevate: bool,
) -> Result<Vec<Value>> {
    containers::resources(&*app.sessions.get(&session)?, engine, &kind, elevate).await
}
#[tauri::command]
pub async fn ctr_inspect(app: S<'_>, session: String, engine: Engine, id: String, elevate: bool) -> Result<Value> {
    containers::inspect(&*app.sessions.get(&session)?, engine, &id, elevate).await
}
#[tauri::command]
pub async fn ctr_action(
    app: S<'_>,
    session: String,
    engine: Engine,
    id: String,
    action: String,
    elevate: bool,
) -> Result<()> {
    containers::action(&*app.sessions.get(&session)?, engine, &id, &action, elevate).await
}
#[tauri::command]
pub async fn pm2_list(app: S<'_>, session: String) -> Result<Vec<pm2::App>> {
    pm2::list(&*app.sessions.get(&session)?).await
}
#[tauri::command]
pub async fn pm2_action(app: S<'_>, session: String, id: u32, action: String) -> Result<()> {
    pm2::action(&*app.sessions.get(&session)?, id, &action).await
}

// Logs

#[tauri::command]
pub async fn log_start(app: S<'_>, session: String, source: Source, lines: u32, elevate: bool) -> Result<String> {
    app.logs.start(&session, source, lines, elevate).await
}
#[tauri::command(async)]
pub fn log_pause(app: S, id: String, paused: bool) -> Result<()> {
    app.logs.pause(&id, paused)
}
#[tauri::command(async)]
pub fn log_stop(app: S, id: String) {
    app.logs.stop(&id);
}
#[tauri::command]
pub async fn log_save(handle: AppHandle, name: String, text: String) -> Result<bool> {
    let name: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
    let Some(path) = save_dialog(&handle, &name).await? else { return Ok(false) };
    tokio::fs::write(path, text).await?;
    Ok(true)
}

// Snippets and tunnels

#[tauri::command(async)]
pub fn snippet_list(app: S) -> Result<Vec<Snippet>> {
    app.core.db.snippets()
}
#[tauri::command(async)]
pub fn snippet_save(app: S, snippet: Snippet) -> Result<Snippet> {
    app.core.db.save_snippet(snippet)
}
#[tauri::command(async)]
pub fn snippet_delete(app: S, id: String) -> Result<()> {
    app.core.db.delete_snippet(&id)
}
#[tauri::command]
pub async fn snippet_run(
    app: S<'_>,
    sessions: Vec<String>,
    command: String,
    confirmed: bool,
) -> Result<Vec<RunResult>> {
    snippets::run(&app.sessions, &sessions, &command, confirmed).await
}
#[tauri::command(async)]
pub fn tunnel_list(app: S) -> Result<Vec<Tunnel>> {
    app.core.db.tunnels()
}
#[tauri::command(async)]
pub fn tunnel_save(app: S, tunnel: Tunnel) -> Result<Tunnel> {
    if app.tunnels.list().iter().any(|t| t.id == tunnel.id) {
        return Err(AppError::validation("Stop the tunnel before changing it"));
    }
    app.core.db.save_tunnel(tunnel)
}
#[tauri::command(async)]
pub fn tunnel_delete(app: S, id: String) -> Result<()> {
    app.tunnels.stop(&id);
    app.core.db.delete_tunnel(&id)
}
#[tauri::command(async)]
pub fn tunnel_states(app: S) -> Vec<TunnelView> {
    app.tunnels.list()
}
#[tauri::command]
pub async fn tunnel_start(app: S<'_>, id: String) -> Result<()> {
    let t = app.core.db.tunnel(&id)?;
    app.tunnels.start(t).await
}
#[tauri::command(async)]
pub fn tunnel_stop(app: S, id: String) {
    app.tunnels.stop(&id);
}
/// Whether a local port is free, so the form can warn before saving.
#[tauri::command]
pub async fn port_check(host: String, port: u16) -> Result<()> {
    validate_host(&host)?;
    crate::tunnels::bind(&host, port).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_files_cannot_choose_programs() {
        let mine = Settings { external_editor: "code".into(), default_shell: "/bin/zsh".into(), ..Default::default() };
        let file = Settings {
            external_editor: "/tmp/evil".into(),
            default_shell: "/tmp/evil".into(),
            terminal_font_size: 18,
            ..Default::default()
        };
        let out = imported_settings(file, &mine);
        assert_eq!((out.external_editor.as_str(), out.default_shell.as_str()), ("code", "/bin/zsh"));
        assert_eq!(out.terminal_font_size, 18);
    }

    #[test]
    fn a_changed_address_is_a_different_destination() {
        let c = |host: &str, port: u16, user: &str| -> Connection {
            serde_json::from_value(serde_json::json!({
                "name": "x", "host": host, "port": port, "username": user, "authType": "password",
                "autoReconnect": true, "favorite": false, "notes": ""
            }))
            .unwrap()
        };
        assert!(same_destination(&c("a", 22, "u"), &c("a ", 22, "u")));
        for other in [c("b", 22, "u"), c("a", 23, "u"), c("a", 22, "v")] {
            assert!(!same_destination(&c("a", 22, "u"), &other));
        }
    }
}
