//! Wires the core to the desktop shell.

use crate::{
    commands as c,
    db::Db,
    events::{EventSink, PromptBroker},
    external_edit::ExternalEdits,
    logs::LogManager,
    monitor::Monitor,
    process::ProcessCache,
    secrets::KeyringStore,
    ssh::{
        SessionManager,
        known_hosts::KnownHosts,
        session::{Core, user_known_hosts},
    },
    sync::SyncManager,
    terminal::TerminalManager,
    transfer::TransferManager,
    tunnels::TunnelManager,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tokio_util::sync::CancellationToken;

/// uid -> user name, gid -> group name.
pub type Names = Arc<(HashMap<u32, String>, HashMap<u32, String>)>;

pub struct App {
    pub core: Arc<Core>,
    pub prompts: Arc<PromptBroker>,
    pub sessions: Arc<SessionManager>,
    pub terminals: Arc<TerminalManager>,
    pub transfers: Arc<TransferManager>,
    pub sync: SyncManager,
    pub monitor: Arc<Monitor>,
    pub logs: Arc<LogManager>,
    pub tunnels: Arc<TunnelManager>,
    pub edits: Arc<ExternalEdits>,
    pub processes: ProcessCache,
    pub search: Mutex<CancellationToken>,
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    names: Mutex<HashMap<String, Names>>,
}

struct WindowSink(AppHandle);

impl EventSink for WindowSink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        if let Err(e) = self.0.emit(event, payload) {
            log::warn!("could not deliver {event}: {e}");
        }
    }
}

pub fn parse_names(text: &str) -> HashMap<u32, String> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            Some((f.nth(1)?.parse().ok()?, name.to_string()))
        })
        .collect()
}

impl App {
    fn new(handle: &AppHandle) -> Result<Self, Box<dyn std::error::Error>> {
        let data_dir = handle.path().app_data_dir()?;
        let log_dir = handle.path().app_log_dir()?;
        std::fs::create_dir_all(&data_dir)?;
        let db = Db::open(&data_dir.join("bakussh.db"))?;
        let settings = db.settings();
        crate::logging::init(&log_dir, &settings.log_level);
        db.prune_metrics(settings.monitor_retention_days)?;
        let edits_dir = handle.path().app_cache_dir()?.join("edits");
        // Copies left by a crash are removed; saved edits were already uploaded or declined.
        let _ = std::fs::remove_dir_all(&edits_dir);

        let sink: Arc<dyn EventSink> = Arc::new(WindowSink(handle.clone()));
        let prompts = Arc::new(PromptBroker::new(sink.clone()));
        let core = Arc::new(Core {
            db,
            secrets: Arc::new(KeyringStore),
            known_hosts: KnownHosts::new(data_dir.join("known_hosts"), user_known_hosts()),
            prompter: prompts.clone(),
            sink,
        });
        let sessions = Arc::new(SessionManager::new(core.clone()));
        Ok(Self {
            terminals: TerminalManager::new(core.clone(), sessions.clone()),
            transfers: TransferManager::new(core.clone(), sessions.clone()),
            sync: SyncManager::new(core.clone(), sessions.clone()),
            monitor: Monitor::new(core.clone(), sessions.clone()),
            logs: LogManager::new(core.clone(), sessions.clone()),
            tunnels: TunnelManager::new(core.clone(), sessions.clone()),
            edits: ExternalEdits::new(core.clone(), sessions.clone(), edits_dir),
            processes: ProcessCache::default(),
            search: Mutex::default(),
            names: Mutex::default(),
            core,
            prompts,
            sessions,
            data_dir,
            log_dir,
        })
    }

    /// Owner names for SFTP listings, which only carry numbers. Read once per session.
    pub async fn names(&self, session: &str) -> Names {
        if let Some(n) = self.names.lock().unwrap().get(session) {
            return n.clone();
        }
        let Ok(s) = self.sessions.get(session) else { return Names::default() };
        let read = "cat /etc/passwd 2>/dev/null; echo @@; cat /etc/group 2>/dev/null; exit 0";
        let Ok(out) = s.exec_script(read).await else { return Names::default() };
        let text = out.text();
        let (users, groups) = text.split_once("@@").unwrap_or((&text, ""));
        let names = Arc::new((parse_names(users), parse_names(groups)));
        self.names.lock().unwrap().insert(session.into(), names.clone());
        names
    }

    async fn shutdown(&self) {
        self.terminals.close_all();
        self.logs.stop_all();
        self.transfers.cancel_all();
        self.tunnels.stop_all();
        self.edits.close_all();
        self.sessions.shutdown().await;
        log::info!("shut down");
    }
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let state = App::new(app.handle())?;
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            c::app_info,
            c::settings_get,
            c::settings_set,
            c::layout_get,
            c::layout_set,
            c::config_export,
            c::config_import,
            c::conn_list,
            c::conn_save,
            c::conn_duplicate,
            c::conn_delete,
            c::credentials_forget,
            c::group_list,
            c::group_save,
            c::group_delete,
            c::history_list,
            c::history_clear,
            c::ssh_config_read,
            c::ssh_config_import,
            c::known_hosts_list,
            c::known_hosts_remove,
            c::session_connect,
            c::session_quick,
            c::session_reconnect,
            c::session_disconnect,
            c::session_forget,
            c::session_list,
            c::prompt_answer,
            c::term_open,
            c::term_write,
            c::term_resize,
            c::term_ack,
            c::term_close,
            c::fs_list,
            c::fs_create,
            c::fs_rename,
            c::fs_delete,
            c::fs_chmod,
            c::fs_relocate,
            c::fs_search,
            c::fs_search_cancel,
            c::fs_read,
            c::fs_write,
            c::edit_open,
            c::edit_upload,
            c::edit_close,
            c::edit_list,
            c::xfer_conflicts,
            c::xfer_enqueue,
            c::xfer_list,
            c::xfer_cancel,
            c::xfer_retry,
            c::xfer_clear,
            c::xfer_history,
            c::xfer_history_clear,
            c::sync_profiles,
            c::sync_profile_save,
            c::sync_profile_delete,
            c::sync_compare,
            c::sync_execute,
            c::sync_cancel,
            c::monitor_start,
            c::monitor_stop,
            c::monitor_stored,
            c::proc_list,
            c::proc_signal,
            c::svc_list,
            c::svc_details,
            c::svc_action,
            c::ctr_detect,
            c::ctr_list,
            c::ctr_resources,
            c::ctr_inspect,
            c::ctr_action,
            c::pm2_list,
            c::pm2_action,
            c::log_start,
            c::log_pause,
            c::log_stop,
            c::log_save,
            c::snippet_list,
            c::snippet_save,
            c::snippet_delete,
            c::snippet_run,
            c::tunnel_list,
            c::tunnel_save,
            c::tunnel_delete,
            c::tunnel_states,
            c::tunnel_start,
            c::tunnel_stop,
            c::port_check,
        ])
        .build(tauri::generate_context!())
        .expect("BakuSSH could not start");
    app.run(|handle, event| {
        if let RunEvent::Exit = event
            && let Some(state) = handle.try_state::<App>()
        {
            tauri::async_runtime::block_on(state.shutdown());
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn passwd_names() {
        let n = super::parse_names("root:x:0:0:root:/root:/bin/sh\nbad line\nbaku:x:1000:1000::/home/baku:/bin/zsh\n");
        assert_eq!((n.len(), n[&1000].as_str()), (2, "baku"));
    }
}
