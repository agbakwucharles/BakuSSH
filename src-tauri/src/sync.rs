//! Directory comparison and synchronization. Every run executes a previewed plan, and each item is
//! checked again just before it is changed.

use crate::{
    db::SyncBase,
    error::{AppError, ErrorKind, Result},
    fs::{Entry, Exclusions, Fs, Kind, WalkItem, walk},
    models::new_id,
    ssh::{Cmd, Session, SessionManager, session::Core},
    transfer::{CopyJob, Policy, copy_file},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Upload,
    Download,
    Both,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncOptions {
    pub direction: Direction,
    pub checksum: bool,
    /// Propagate deletions. Off unless the user turns it on, and confirmed again on every run.
    pub delete: bool,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Upload,
    Download,
    DeleteLocal,
    DeleteRemote,
    Conflict,
    /// A file on one side and a folder on the other. Never changed automatically.
    Blocked,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub rel: String,
    pub is_dir: bool,
    pub action: Action,
    pub reason: &'static str,
    pub size: u64,
    #[serde(skip)]
    local: Option<Entry>,
    #[serde(skip)]
    remote: Option<Entry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub id: String,
    pub local_path: String,
    pub remote_path: String,
    pub items: Vec<PlanItem>,
    pub unchanged: u64,
    pub ignored_links: u64,
    /// Files only on the receiving side that were left alone because deletion is off.
    pub extra: u64,
    pub delete_enabled: bool,
    #[serde(skip)]
    session: String,
    #[serde(skip)]
    pair: String,
    #[serde(skip)]
    same: Vec<(String, u64, i64, i64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    KeepLocal,
    KeepRemote,
    Skip,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub uploaded: u64,
    pub downloaded: u64,
    pub deleted: u64,
    pub skipped: u64,
    pub bytes: u64,
    pub failures: Vec<Failure>,
    pub duration_ms: u64,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Failure {
    pub rel: String,
    pub error: String,
}

/// Some filesystems store times with two-second steps.
const TOLERANCE: i64 = 2;

fn same_time(a: Option<i64>, b: Option<i64>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if (a - b).abs() <= TOLERANCE)
}

type Tree = BTreeMap<String, Entry>;

/// `hashes` holds rel -> equal content, filled only for checksum mode.
fn differs(l: &Entry, r: &Entry, rel: &str, hashes: Option<&HashMap<String, bool>>) -> bool {
    if l.size != r.size {
        return true;
    }
    match hashes {
        Some(h) => !h.get(rel).copied().unwrap_or(false),
        None => !same_time(l.mtime, r.mtime),
    }
}

/// Path, size, local time and remote time of a file that is the same on both sides.
type Unchanged = (String, u64, i64, i64);

fn plan_items(
    local: &Tree,
    remote: &Tree,
    base: &HashMap<String, SyncBase>,
    opts: &SyncOptions,
    hashes: Option<&HashMap<String, bool>>,
) -> (Vec<PlanItem>, Vec<Unchanged>, u64) {
    let mut items = Vec::new();
    let mut same = Vec::new();
    let mut extra = 0;
    let mut names: Vec<&String> = local.keys().chain(remote.keys()).collect();
    names.sort();
    names.dedup();
    for rel in names {
        let (l, r) = (local.get(rel), remote.get(rel));
        let mut push = |action, reason| {
            let e = match action {
                Action::Download | Action::DeleteRemote => r.or(l),
                _ => l.or(r),
            };
            items.push(PlanItem {
                rel: rel.clone(),
                is_dir: e.is_some_and(|e| e.kind == Kind::Dir),
                action,
                reason,
                size: e.filter(|e| e.kind == Kind::File).map_or(0, |e| e.size),
                local: l.cloned(),
                remote: r.cloned(),
            });
        };
        let known = base.get(rel);
        let changed = |e: &Entry, mtime: fn(&SyncBase) -> i64| {
            known.is_none_or(|b| b.size != e.size || Some(mtime(b)) != e.mtime)
        };
        match (l, r) {
            (Some(l), Some(r)) if l.kind != r.kind => push(Action::Blocked, "File on one side, folder on the other"),
            (Some(l), Some(_)) if l.kind == Kind::Dir => {}
            (Some(l), Some(r)) => {
                if !differs(l, r, rel, hashes) {
                    same.push((rel.clone(), l.size, l.mtime.unwrap_or(0), r.mtime.unwrap_or(0)));
                    continue;
                }
                let newer = |a: &Entry, b: &Entry| a.mtime.unwrap_or(0) > b.mtime.unwrap_or(0) + TOLERANCE;
                match opts.direction {
                    Direction::Upload if newer(r, l) => push(Action::Conflict, "The remote file is newer"),
                    Direction::Upload => push(Action::Upload, "Changed"),
                    Direction::Download if newer(l, r) => push(Action::Conflict, "The local file is newer"),
                    Direction::Download => push(Action::Download, "Changed"),
                    Direction::Both => match (known, changed(l, |b| b.local_mtime), changed(r, |b| b.remote_mtime)) {
                        (Some(_), true, false) => push(Action::Upload, "Changed locally"),
                        (Some(_), false, true) => push(Action::Download, "Changed remotely"),
                        (Some(_), _, _) => push(Action::Conflict, "Changed on both sides"),
                        (None, _, _) => push(Action::Conflict, "Different, with no earlier sync to compare"),
                    },
                }
            }
            (Some(l), None) => match opts.direction {
                Direction::Upload => push(Action::Upload, "New"),
                Direction::Download if opts.delete => push(Action::DeleteLocal, "Not on the server"),
                Direction::Download => extra += 1,
                Direction::Both if known.is_some() && l.kind == Kind::File => {
                    if changed(l, |b| b.local_mtime) {
                        push(Action::Conflict, "Changed locally, deleted remotely")
                    } else if opts.delete {
                        push(Action::DeleteLocal, "Deleted remotely")
                    } else {
                        extra += 1
                    }
                }
                Direction::Both => push(Action::Upload, "New"),
            },
            (None, Some(r)) => match opts.direction {
                Direction::Download => push(Action::Download, "New"),
                Direction::Upload if opts.delete => push(Action::DeleteRemote, "Not on this computer"),
                Direction::Upload => extra += 1,
                Direction::Both if known.is_some() && r.kind == Kind::File => {
                    if changed(r, |b| b.remote_mtime) {
                        push(Action::Conflict, "Changed remotely, deleted locally")
                    } else if opts.delete {
                        push(Action::DeleteRemote, "Deleted locally")
                    } else {
                        extra += 1
                    }
                }
                Direction::Both => push(Action::Download, "New"),
            },
            (None, None) => {}
        }
    }
    (items, same, extra)
}

async fn hash_stream(fs: &Fs, path: &str) -> Result<String> {
    let mut r = fs.open_read(path, 0).await?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = r.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Hash on the server when it can, otherwise read the file over SFTP.
async fn hash_remote(session: &Session, fs: &Fs, path: &str) -> Result<String> {
    if let Ok(cmd) = Cmd::new("sha256sum").lit("--").arg(path)
        && let Ok(out) = session
            .exec_with(
                cmd.as_str(),
                None,
                crate::ssh::exec::Limits { time: Duration::from_secs(600), bytes: 64 * 1024 },
            )
            .await
        && out.ok()
        && let Some(h) = out.text().trim_start_matches('\\').get(..64)
        && h.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(h.to_string());
    }
    hash_stream(fs, path).await
}

pub struct SyncManager {
    core: Arc<Core>,
    sessions: Arc<SessionManager>,
    plans: Mutex<HashMap<String, Arc<Plan>>>,
    running: Mutex<HashMap<String, CancellationToken>>,
}

/// Keeps a task cancellable by id for as long as it runs.
struct Running<'a>(&'a SyncManager, String, CancellationToken);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.running.lock().unwrap().remove(&self.1);
    }
}

impl SyncManager {
    pub fn new(core: Arc<Core>, sessions: Arc<SessionManager>) -> Self {
        Self { core, sessions, plans: Mutex::default(), running: Mutex::default() }
    }

    fn begin(&self, id: &str) -> Running<'_> {
        let t = CancellationToken::new();
        self.running.lock().unwrap().insert(id.into(), t.clone());
        Running(self, id.into(), t)
    }

    pub fn cancel(&self, id: &str) {
        if let Some(t) = self.running.lock().unwrap().get(id) {
            t.cancel();
        }
    }

    /// Dry run: compare both sides and return what a sync would do. `task` lets the UI cancel it.
    pub async fn compare(
        &self,
        task: &str,
        session_id: &str,
        local: &str,
        remote: &str,
        opts: &SyncOptions,
    ) -> Result<Plan> {
        let run = self.begin(task);
        let session = self.sessions.get(session_id)?;
        let _hold = session.hold();
        let rfs = Fs::Remote(session.transfer_sftp().await?);
        let exclude = Exclusions::new(&opts.exclude)?;
        let local = Fs::Local.canonicalize(local).await?;
        let remote = rfs.canonicalize(remote).await?;
        for (fs, p) in [(&Fs::Local, &local), (&rfs, &remote)] {
            if fs.stat(p).await?.kind != Kind::Dir {
                return Err(AppError::validation(format!("{p} is not a folder")));
            }
        }
        let (l, r) = tokio::try_join!(
            walk(&Fs::Local, &local, Some(&exclude), &run.2),
            walk(&rfs, &remote, Some(&exclude), &run.2),
        )?;
        let mut links = 0;
        let mut tree = |items: Vec<WalkItem>| -> Tree {
            items
                .into_iter()
                .filter(|i| {
                    let keep = matches!(i.entry.kind, Kind::File | Kind::Dir);
                    links += u64::from(!keep);
                    keep && !i.rel.ends_with(".bakussh-part")
                })
                .map(|i| (i.rel, i.entry))
                .collect()
        };
        let (l, r) = (tree(l), tree(r));

        let hashes = if opts.checksum {
            let mut h = HashMap::new();
            for (rel, a) in l.iter().filter(|(_, e)| e.kind == Kind::File) {
                let Some(b) = r.get(rel).filter(|b| b.kind == Kind::File && b.size == a.size) else { continue };
                if run.2.is_cancelled() {
                    return Err(AppError::cancelled());
                }
                let (x, y) = tokio::try_join!(hash_stream(&Fs::Local, &a.path), hash_remote(&session, &rfs, &b.path))?;
                h.insert(rel.clone(), x == y);
            }
            Some(h)
        } else {
            None
        };

        let pair = format!("{session_id}\0{local}\0{remote}");
        let base = if opts.direction == Direction::Both {
            self.core.db.sync_base(&pair)?.into_iter().map(|b| (b.rel.clone(), b)).collect()
        } else {
            HashMap::new()
        };
        let (items, same, extra) = plan_items(&l, &r, &base, opts, hashes.as_ref());
        let plan = Plan {
            id: new_id(),
            local_path: local,
            remote_path: remote,
            items,
            unchanged: same.len() as u64,
            ignored_links: links,
            extra,
            delete_enabled: opts.delete,
            session: session_id.into(),
            pair,
            same,
        };
        let mut plans = self.plans.lock().unwrap();
        // Only recent previews can be run, which also bounds memory.
        if plans.len() >= 5 {
            plans.clear();
        }
        plans.insert(plan.id.clone(), Arc::new(plan.clone()));
        Ok(plan)
    }

    pub async fn execute(
        &self,
        plan_id: &str,
        resolutions: &HashMap<String, Resolution>,
        confirm_deletes: bool,
    ) -> Result<Report> {
        let plan = self
            .plans
            .lock()
            .unwrap()
            .remove(plan_id)
            .ok_or_else(|| AppError::not_found("This preview has expired. Compare the folders again."))?;
        let run = self.begin(plan_id);
        let cancel = &run.2;
        let session = self.sessions.get(&plan.session)?;
        let _hold = session.hold();
        let rfs = Fs::Remote(session.transfer_sftp().await?);
        let lfs = Fs::Local;
        let started = Instant::now();
        let mut report = Report::default();
        let mut base: Vec<SyncBase> = plan
            .same
            .iter()
            .map(|(rel, size, l, r)| SyncBase { rel: rel.clone(), size: *size, local_mtime: *l, remote_mtime: *r })
            .collect();
        let mut gone: Vec<String> = Vec::new();
        let done = AtomicU64::new(0);
        let total = plan.items.len();
        let mut last_emit = Instant::now();
        let is_delete = |a: Action| matches!(a, Action::DeleteLocal | Action::DeleteRemote);

        // Copies go parents first; deletions run last, children first.
        let deletes = plan.items.iter().rev().filter(|i| is_delete(i.action));
        let order = plan.items.iter().filter(|i| !is_delete(i.action)).chain(deletes);
        for (n, item) in order.enumerate() {
            if cancel.is_cancelled() {
                report.cancelled = true;
                break;
            }
            if last_emit.elapsed() > Duration::from_millis(200) || n == 0 {
                last_emit = Instant::now();
                self.core.emit(
                    "sync-progress",
                    json!({ "id": plan_id, "done": n, "total": total, "bytes": done.load(Relaxed), "current": item.rel }),
                );
            }
            let action = match (item.action, resolutions.get(&item.rel)) {
                (Action::Conflict, Some(Resolution::KeepLocal)) if item.local.is_some() => Action::Upload,
                (Action::Conflict, Some(Resolution::KeepRemote)) if item.remote.is_some() => Action::Download,
                (Action::Conflict | Action::Blocked, _) | (_, Some(Resolution::Skip)) => {
                    report.skipped += 1;
                    continue;
                }
                (a, _) if is_delete(a) && !(plan.delete_enabled && confirm_deletes) => {
                    report.skipped += 1;
                    continue;
                }
                (a, _) => a,
            };
            let lp = lfs.join(&plan.local_path, &item.rel);
            let rp = rfs.join(&plan.remote_path, &item.rel);
            let result = async {
                // Whatever is about to be replaced or deleted must still match the preview.
                let (tfs, tpath, expected) = match action {
                    Action::Upload | Action::DeleteRemote => (&rfs, &rp, &item.remote),
                    _ => (&lfs, &lp, &item.local),
                };
                let current = tfs.lstat_opt(tpath).await?;
                let id = |e: &Option<Entry>| {
                    e.as_ref().map(|e| (e.kind, (e.kind == Kind::File).then_some((e.size, e.mtime))))
                };
                if id(&current) != id(expected) && !(item.is_dir && current.is_some()) {
                    return Err(AppError::new(ErrorKind::Conflict, "Changed since the preview, so it was left alone"));
                }
                match action {
                    Action::Upload | Action::Download => {
                        let up = action == Action::Upload;
                        let (sfs, dfs, dpath, src) = if up {
                            (&lfs, &rfs, &rp, item.local.as_ref())
                        } else {
                            (&rfs, &lfs, &lp, item.remote.as_ref())
                        };
                        if item.is_dir {
                            return dfs.ensure_real_dir(dpath).await;
                        }
                        let src = src.ok_or_else(|| AppError::internal("missing source"))?;
                        copy_file(CopyJob {
                            src_fs: sfs,
                            src,
                            dst_fs: dfs,
                            dst: dpath,
                            origin: if up { "" } else { &plan.session },
                            policy: Policy::Overwrite,
                            done: &done,
                            cancel,
                        })
                        .await?;
                        Ok(())
                    }
                    Action::DeleteLocal if item.is_dir => lfs.remove_dir(&lp).await,
                    Action::DeleteLocal => lfs.remove_file(&lp).await,
                    Action::DeleteRemote if item.is_dir => rfs.remove_dir(&rp).await,
                    Action::DeleteRemote => rfs.remove_file(&rp).await,
                    _ => Ok(()),
                }
            }
            .await;
            match result {
                Ok(()) => {
                    match action {
                        Action::Upload => report.uploaded += 1,
                        Action::Download => report.downloaded += 1,
                        _ => {
                            report.deleted += 1;
                            gone.push(item.rel.clone());
                        }
                    }
                    let source = if action == Action::Upload { &item.local } else { &item.remote };
                    if let Some(e) = source.as_ref().filter(|e| e.kind == Kind::File && !is_delete(action)) {
                        // Record what is really on disk: not every server keeps modification times.
                        let l = lfs.lstat(&lp).await.ok().and_then(|e| e.mtime).unwrap_or(0);
                        let r = rfs.lstat(&rp).await.ok().and_then(|e| e.mtime).unwrap_or(0);
                        base.push(SyncBase { rel: item.rel.clone(), size: e.size, local_mtime: l, remote_mtime: r });
                    }
                }
                Err(e) if e.kind == ErrorKind::Cancelled => {
                    report.cancelled = true;
                    break;
                }
                Err(e) => {
                    let lost = e.kind == ErrorKind::Network;
                    report.failures.push(Failure { rel: item.rel.clone(), error: e.message });
                    if lost {
                        break;
                    }
                }
            }
        }
        report.bytes = done.load(Relaxed);
        report.duration_ms = started.elapsed().as_millis() as u64;
        self.core.db.update_sync_base(&plan.pair, &base, &gone)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(size: u64, mtime: i64) -> Entry {
        Entry {
            name: String::new(),
            path: String::new(),
            kind: Kind::File,
            size,
            mtime: Some(mtime),
            mode: None,
            uid: None,
            gid: None,
            owner: None,
            group: None,
            link_target: None,
            target_is_dir: false,
        }
    }
    fn tree(items: &[(&str, u64, i64)]) -> Tree {
        items.iter().map(|(n, s, t)| (n.to_string(), file(*s, *t))).collect()
    }
    fn actions(
        l: &Tree,
        r: &Tree,
        base: &[(&str, u64, i64, i64)],
        direction: Direction,
        delete: bool,
    ) -> Vec<(String, Action)> {
        let base = base
            .iter()
            .map(|(n, s, a, b)| {
                (n.to_string(), SyncBase { rel: n.to_string(), size: *s, local_mtime: *a, remote_mtime: *b })
            })
            .collect();
        let opts = SyncOptions { direction, delete, ..Default::default() };
        plan_items(l, r, &base, &opts, None).0.into_iter().map(|i| (i.rel, i.action)).collect()
    }

    #[test]
    fn one_way_never_deletes_unless_enabled() {
        let l = tree(&[("new", 1, 10), ("same", 2, 10), ("changed", 3, 20)]);
        let r = tree(&[("same", 2, 11), ("changed", 4, 10), ("extra", 1, 1)]);
        assert_eq!(
            actions(&l, &r, &[], Direction::Upload, false),
            [("changed".into(), Action::Upload), ("new".into(), Action::Upload)]
        );
        assert!(actions(&l, &r, &[], Direction::Upload, true).contains(&("extra".into(), Action::DeleteRemote)));
    }

    #[test]
    fn newer_destination_is_a_conflict() {
        let (old, new) = (tree(&[("f", 1, 10)]), tree(&[("f", 2, 99)]));
        assert_eq!(actions(&old, &new, &[], Direction::Upload, false)[0].1, Action::Conflict);
        assert_eq!(actions(&new, &old, &[], Direction::Download, false)[0].1, Action::Conflict);
    }

    #[test]
    fn two_way_uses_the_last_sync_to_tell_edits_from_deletions() {
        let base = [("f", 1u64, 10i64, 10i64)];
        let was = tree(&[("f", 1, 10)]);
        let edited = tree(&[("f", 2, 50)]);
        let edited2 = tree(&[("f", 3, 60)]);
        let none = tree(&[]);
        let run = |l: &Tree, r: &Tree, del| actions(l, r, &base, Direction::Both, del);
        assert_eq!(run(&edited, &was, false)[0].1, Action::Upload);
        assert_eq!(run(&was, &edited, false)[0].1, Action::Download);
        assert_eq!(run(&edited, &edited2, false)[0].1, Action::Conflict);
        assert_eq!(run(&edited, &none, true)[0].1, Action::Conflict);
        assert!(run(&was, &none, false).is_empty(), "deletion is off by default");
        assert_eq!(run(&was, &none, true)[0].1, Action::DeleteLocal);
        assert_eq!(run(&none, &was, true)[0].1, Action::DeleteRemote);
        assert_eq!(actions(&was, &edited, &[], Direction::Both, false)[0].1, Action::Conflict);
    }
}
