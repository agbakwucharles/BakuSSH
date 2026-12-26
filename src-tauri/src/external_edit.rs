//! Edit a remote file in a desktop editor: download to a private folder, watch for saves, and
//! upload only after the user confirms in the UI.

use crate::{
    error::{AppError, ErrorKind, Result},
    fs::{Fs, base_name, validate_name},
    models::new_id,
    ssh::{SessionManager, session::Core},
};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const MAX_EDIT: u64 = 20 * 1024 * 1024;

#[derive(Clone)]
struct Edit {
    session: String,
    remote: String,
    local: PathBuf,
    /// Remote size and time at download, to notice edits made by someone else.
    seen: (u64, Option<i64>),
    cancel: CancellationToken,
}

#[derive(Serialize)]
pub struct EditView {
    pub id: String,
    pub session: String,
    pub path: String,
}

pub struct ExternalEdits {
    core: Arc<Core>,
    sessions: Arc<SessionManager>,
    dir: PathBuf,
    open: Mutex<HashMap<String, Edit>>,
}

fn launch(editor: &str, file: &std::path::Path) -> Result<()> {
    let editor = editor.trim();
    // Default handlers could run a downloaded script, so only text editors are used.
    let (program, args): (&str, &[&str]) = if !editor.is_empty() {
        if cfg!(target_os = "macos") && editor.ends_with(".app") { ("open", &["-a"]) } else { (editor, &[]) }
    } else if cfg!(target_os = "macos") {
        ("open", &["-t"])
    } else if cfg!(windows) {
        ("notepad.exe", &[])
    } else {
        return Err(AppError::validation("Choose an external editor in Settings, Files first"));
    };
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    if program == "open" && args == ["-a"] {
        cmd.arg(editor);
    }
    let mut child = cmd
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::new(ErrorKind::Io, format!("Could not start the editor \"{program}\": {e}")))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

impl ExternalEdits {
    pub fn new(core: Arc<Core>, sessions: Arc<SessionManager>, dir: PathBuf) -> Arc<Self> {
        Arc::new(Self { core, sessions, dir, open: Mutex::default() })
    }

    pub async fn open(self: &Arc<Self>, session: &str, remote: &str) -> Result<String> {
        let fs = Fs::Remote(self.sessions.get(session)?.sftp().await?);
        let name = base_name(remote);
        validate_name(&name)?;
        let meta = fs.stat(remote).await?;
        let (data, more) = fs.read_limited(remote, MAX_EDIT).await?;
        if more {
            return Err(AppError::validation("This file is too large to edit. Download it instead."));
        }
        let id = new_id();
        let dir = self.dir.join(&id);
        tokio::fs::create_dir_all(&dir).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).await?;
        }
        let local = dir.join(&name);
        tokio::fs::write(&local, data).await?;
        if let Err(e) = launch(&self.core.db.settings().external_editor, &local) {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return Err(e);
        }
        let edit = Edit {
            session: session.into(),
            remote: remote.into(),
            local: local.clone(),
            seen: (meta.size, meta.mtime),
            cancel: CancellationToken::new(),
        };
        let cancel = edit.cancel.clone();
        self.open.lock().unwrap().insert(id.clone(), edit);
        let (me, eid, remote) = (self.clone(), id.clone(), remote.to_string());
        tokio::spawn(async move {
            let modified = || std::fs::metadata(&local).and_then(|m| m.modified()).ok();
            let mut last = modified();
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
                let now = modified();
                if now.is_some() && now != last {
                    last = now;
                    me.core.emit("external-edit-changed", json!({ "id": eid, "path": remote }));
                }
            }
        });
        Ok(id)
    }

    /// Upload the saved copy. Unless forced, stops if the remote file changed in the meantime.
    pub async fn upload(&self, id: &str, force: bool) -> Result<()> {
        let edit = self
            .open
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::not_found("This file is no longer being edited"))?;
        let fs = Fs::Remote(self.sessions.get(&edit.session)?.sftp().await?);
        if !force {
            let now = fs.stat(&edit.remote).await?;
            if (now.size, now.mtime) != edit.seen {
                return Err(AppError::new(ErrorKind::Conflict, "The file on the server was changed by someone else"));
            }
        }
        let data = tokio::fs::read(&edit.local).await?;
        let saved = fs.write_all(&edit.remote, &data).await?;
        if let Some(e) = self.open.lock().unwrap().get_mut(id) {
            e.seen = (saved.size, saved.mtime);
        }
        Ok(())
    }

    pub fn close(&self, id: &str) {
        if let Some(e) = self.open.lock().unwrap().remove(id) {
            e.cancel.cancel();
            let _ = std::fs::remove_dir_all(self.dir.join(id));
        }
    }
    pub fn close_all(&self) {
        let ids: Vec<_> = self.open.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.close(&id);
        }
    }
    pub fn list(&self) -> Vec<EditView> {
        self.open
            .lock()
            .unwrap()
            .iter()
            .map(|(id, e)| EditView { id: id.clone(), session: e.session.clone(), path: e.remote.clone() })
            .collect()
    }
}
