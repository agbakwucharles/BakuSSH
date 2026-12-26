//! Transfer queue and the streaming copy used by transfers and synchronization.

use crate::{
    error::{AppError, ErrorKind, Result},
    fs::{Entry, Exclusions, Fs, Kind, base_name, validate_name, walk},
    models::{TransferRecord, new_id, now},
    ssh::{
        SessionManager,
        session::{Core, InUse},
    },
};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const CHUNK: usize = 256 * 1024;
const MAX_JOBS: usize = 2000;
const FILES_PER_JOB: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    /// Report an existing file as an error.
    Fail,
    Overwrite,
    Skip,
    Rename,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Copied {
    Done,
    Skipped,
}

/// Temporary name for a partial copy. It includes the identity of the source, so a changed source
/// never resumes onto stale data.
fn part_path(dst_fs: &Fs, dst: &str, origin: &str, src: &Entry) -> String {
    let id = format!("{origin}\0{}\0{}\0{:?}", src.path, src.size, src.mtime);
    let hash: String = Sha256::digest(id.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect();
    let name: String = base_name(dst).chars().take(60).collect();
    dst_fs.join(&dst_fs.parent(dst), &format!(".{name}.{hash}.bakussh-part"))
}

pub async fn free_name(fs: &Fs, path: &str) -> Result<String> {
    let dir = fs.parent(path);
    let name = base_name(path);
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name.as_str(), ""),
    };
    for n in 1..10_000 {
        let candidate = fs.join(&dir, &format!("{stem} ({n}){ext}"));
        if fs.lstat_opt(&candidate).await?.is_none() {
            return Ok(candidate);
        }
    }
    Err(AppError::new(ErrorKind::Conflict, "No free file name was found"))
}

pub struct CopyJob<'a> {
    pub src_fs: &'a Fs,
    pub src: &'a Entry,
    pub dst_fs: &'a Fs,
    pub dst: &'a str,
    /// Names the source endpoint for resume checks.
    pub origin: &'a str,
    pub policy: Policy,
    pub done: &'a AtomicU64,
    pub cancel: &'a CancellationToken,
}

/// Copy one regular file with constant memory: write to a temporary file, then move it in place.
pub async fn copy_file(job: CopyJob<'_>) -> Result<Copied> {
    let CopyJob { src_fs, src, dst_fs, dst, origin, policy, done, cancel } = job;
    let mut target = dst.to_string();
    let mut mode = src.mode.map(|m| m & 0o777);
    if let Some(existing) = dst_fs.lstat_opt(dst).await? {
        match policy {
            Policy::Fail => return Err(AppError::new(ErrorKind::Conflict, format!("{dst} already exists"))),
            Policy::Skip => return Ok(Copied::Skipped),
            Policy::Rename => target = free_name(dst_fs, dst).await?,
            Policy::Overwrite => {
                if existing.kind == Kind::Symlink {
                    // Update the file behind the link and keep the link itself.
                    target = dst_fs.canonicalize(dst).await?;
                }
                let real = dst_fs.lstat(&target).await?;
                if real.kind != Kind::File {
                    return Err(AppError::new(ErrorKind::Conflict, format!("{dst} is not a regular file")));
                }
                mode = real.mode;
            }
        }
    }
    let part = part_path(dst_fs, &target, origin, src);
    // Rewrite the last stretch in case the previous attempt was cut off mid-write.
    let offset = match dst_fs.lstat_opt(&part).await? {
        Some(p) if p.kind == Kind::File && p.size <= src.size => p.size.saturating_sub(1024 * 1024),
        Some(p) => {
            if p.kind != Kind::File {
                return Err(AppError::new(ErrorKind::Conflict, format!("{part} is in the way")));
            }
            0
        }
        None => 0,
    };
    let copy = async {
        let mut reader = src_fs.open_read(&src.path, offset).await?;
        let mut writer = dst_fs.open_write(&part, offset).await?;
        done.fetch_add(offset, Relaxed);
        let mut total = offset;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = reader.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n]).await?;
            total += n as u64;
            done.fetch_add(n as u64, Relaxed);
        }
        writer.flush().await?;
        writer.shutdown().await?;
        if total < src.size {
            return Err(AppError::new(ErrorKind::Io, format!("{} changed while it was being copied", src.path)));
        }
        Ok(())
    };
    let result = tokio::select! {
        r = copy => r,
        _ = cancel.cancelled() => Err(AppError::cancelled()),
    };
    if let Err(e) = result {
        // A failed copy keeps its partial file so a retry can resume; a cancelled one does not.
        if e.kind == ErrorKind::Cancelled {
            let _ = tokio::time::timeout(Duration::from_secs(5), dst_fs.remove_file(&part)).await;
        }
        return Err(e);
    }
    if let Some(mode) = mode.filter(|_| !cfg!(windows) || !dst_fs.is_local()) {
        // Some servers forbid this; the content still matters more than the mode.
        if let Err(e) = dst_fs.chmod(&part, mode).await {
            log::debug!("could not set the mode of a copied file: {e}");
        }
    }
    if let Some(t) = src.mtime {
        let _ = dst_fs.set_mtime(&part, t).await;
    }
    dst_fs.replace(&part, &target).await?;
    Ok(Copied::Done)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spec {
    /// Session id, or none for this computer.
    pub src_session: Option<String>,
    pub src_path: String,
    pub dst_session: Option<String>,
    pub dst_dir: String,
    pub policy: Policy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

struct Mutable {
    status: Status,
    error: Option<String>,
    current: String,
    speed: f64,
    started_at: i64,
    cancel: CancellationToken,
}

struct Job {
    id: String,
    order: u64,
    spec: Spec,
    kind: &'static str,
    source: String,
    destination: String,
    bytes_done: AtomicU64,
    bytes_total: AtomicU64,
    files_done: AtomicU64,
    files_total: AtomicU64,
    skipped: AtomicU64,
    m: Mutex<Mutable>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub id: String,
    pub order: u64,
    pub kind: &'static str,
    pub source: String,
    pub destination: String,
    pub dst_session: Option<String>,
    pub dst_dir: String,
    pub status: Status,
    pub error: Option<String>,
    pub current: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
    pub skipped: u64,
    pub speed: f64,
    pub eta_secs: Option<u64>,
}

impl Job {
    fn view(&self) -> JobView {
        let m = self.m.lock().unwrap();
        let (done, total) = (self.bytes_done.load(Relaxed), self.bytes_total.load(Relaxed));
        JobView {
            id: self.id.clone(),
            order: self.order,
            kind: self.kind,
            source: self.source.clone(),
            destination: self.destination.clone(),
            dst_session: self.spec.dst_session.clone(),
            dst_dir: self.spec.dst_dir.clone(),
            status: m.status,
            error: m.error.clone(),
            current: m.current.clone(),
            bytes_done: done,
            bytes_total: total,
            files_done: self.files_done.load(Relaxed),
            files_total: self.files_total.load(Relaxed),
            skipped: self.skipped.load(Relaxed),
            speed: m.speed,
            eta_secs: (m.status == Status::Running && m.speed > 1.0)
                .then(|| (total.saturating_sub(done) as f64 / m.speed) as u64),
        }
    }
}

pub struct TransferManager {
    core: Arc<Core>,
    sessions: Arc<SessionManager>,
    jobs: Mutex<HashMap<String, Arc<Job>>>,
    counter: AtomicU64,
}

impl TransferManager {
    pub fn new(core: Arc<Core>, sessions: Arc<SessionManager>) -> Arc<Self> {
        Arc::new(Self { core, sessions, jobs: Mutex::default(), counter: AtomicU64::new(1) })
    }

    async fn endpoint(&self, session: &Option<String>) -> Result<(Fs, Option<InUse>)> {
        match session {
            None => Ok((Fs::Local, None)),
            Some(id) => {
                let s = self.sessions.get(id)?;
                Ok((Fs::Remote(s.transfer_sftp().await?), Some(s.hold())))
            }
        }
    }

    fn label(&self, session: &Option<String>, path: &str) -> String {
        match session.as_ref().and_then(|id| self.sessions.get(id).ok()) {
            Some(s) => format!("{}:{path}", s.profile.name),
            None => path.to_string(),
        }
    }

    /// Which of these sources already exist in the destination folder.
    pub async fn conflicts(&self, specs: &[Spec]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for s in specs {
            let (fs, _hold) = self.endpoint(&s.dst_session).await?;
            let name = base_name(&s.src_path);
            if fs.lstat_opt(&fs.join(&s.dst_dir, &name)).await?.is_some() {
                out.push(name);
            }
        }
        Ok(out)
    }

    pub fn enqueue(self: &Arc<Self>, specs: Vec<Spec>) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        {
            let mut jobs = self.jobs.lock().unwrap();
            if jobs.len() + specs.len() > MAX_JOBS {
                return Err(AppError::validation("The transfer queue is full. Clear finished transfers first."));
            }
            for spec in specs {
                validate_name(&base_name(&spec.src_path))?;
                let kind = match (&spec.src_session, &spec.dst_session) {
                    (None, Some(_)) => "upload",
                    (Some(_), None) => "download",
                    (Some(_), Some(_)) => "relay",
                    (None, None) => "local",
                };
                let job = Arc::new(Job {
                    id: new_id(),
                    order: self.counter.fetch_add(1, Relaxed),
                    kind,
                    source: self.label(&spec.src_session, &spec.src_path),
                    destination: self.label(&spec.dst_session, &spec.dst_dir),
                    spec,
                    bytes_done: 0.into(),
                    bytes_total: 0.into(),
                    files_done: 0.into(),
                    files_total: 0.into(),
                    skipped: 0.into(),
                    m: Mutex::new(Mutable {
                        status: Status::Queued,
                        error: None,
                        current: String::new(),
                        speed: 0.0,
                        started_at: now(),
                        cancel: CancellationToken::new(),
                    }),
                });
                ids.push(job.id.clone());
                self.core.emit("transfer", job.view());
                jobs.insert(job.id.clone(), job);
            }
        }
        self.pump();
        Ok(ids)
    }

    /// Start queued jobs up to the configured concurrency.
    pub fn pump(self: &Arc<Self>) {
        let limit = usize::from(self.core.db.settings().transfer_concurrency);
        let jobs = self.jobs.lock().unwrap();
        let mut running = 0;
        let mut queued = Vec::new();
        for j in jobs.values() {
            match j.m.lock().unwrap().status {
                Status::Running => running += 1,
                Status::Queued => queued.push(j.clone()),
                _ => {}
            }
        }
        queued.sort_by_key(|j| j.order);
        for job in queued.into_iter().take(limit.saturating_sub(running)) {
            {
                let mut m = job.m.lock().unwrap();
                m.status = Status::Running;
                m.started_at = now();
            }
            let me = self.clone();
            tokio::spawn(async move {
                me.run(&job).await;
                me.pump();
            });
        }
    }

    async fn run(&self, job: &Arc<Job>) {
        let cancel = job.m.lock().unwrap().cancel.clone();
        self.core.emit("transfer", job.view());
        let ticker = async {
            let mut last = job.bytes_done.load(Relaxed);
            let period = Duration::from_millis(400);
            loop {
                tokio::time::sleep(period).await;
                let cur = job.bytes_done.load(Relaxed);
                let rate = cur.saturating_sub(last) as f64 / period.as_secs_f64();
                last = cur;
                {
                    let mut m = job.m.lock().unwrap();
                    m.speed = if m.speed == 0.0 { rate } else { m.speed * 0.7 + rate * 0.3 };
                }
                self.core.emit("transfer", job.view());
            }
        };
        let result = tokio::select! {
            r = self.execute(job, &cancel) => r,
            _ = ticker => unreachable!("the ticker never ends"),
        };
        let started_at = {
            let mut m = job.m.lock().unwrap();
            m.speed = 0.0;
            m.current.clear();
            (m.status, m.error) = match result {
                Ok(()) => (Status::Done, None),
                Err(e) if e.kind == ErrorKind::Cancelled => (Status::Cancelled, None),
                Err(e) => (Status::Failed, Some(e.message)),
            };
            m.started_at
        };
        let v = job.view();
        let status = json!(v.status).as_str().unwrap_or_default().to_string();
        let record = TransferRecord {
            id: v.id.clone(),
            kind: v.kind.into(),
            source: v.source.clone(),
            destination: v.destination.clone(),
            bytes: v.bytes_done as i64,
            files: v.files_done as i64,
            status,
            error: v.error.clone(),
            started_at,
            finished_at: now(),
        };
        if let Err(e) = self.core.db.add_transfer(&record) {
            log::warn!("could not record a transfer: {e}");
        }
        self.core.emit("transfer", v);
    }

    async fn execute(&self, job: &Job, cancel: &CancellationToken) -> Result<()> {
        let spec = &job.spec;
        let (src_fs, _a) = self.endpoint(&spec.src_session).await?;
        let (dst_fs, _b) = self.endpoint(&spec.dst_session).await?;
        let origin = spec.src_session.clone().unwrap_or_default();
        let name = base_name(&spec.src_path);
        let mut dst_root = dst_fs.join(&spec.dst_dir, &name);
        let src = src_fs.lstat(&spec.src_path).await?;
        if spec.src_session == spec.dst_session {
            let from = src_fs.canonicalize(&spec.src_path).await?;
            let into = dst_fs.canonicalize(&spec.dst_dir).await?;
            let sep = if src_fs.is_local() { std::path::MAIN_SEPARATOR } else { '/' };
            if into == from || into.starts_with(&format!("{from}{sep}")) {
                return Err(AppError::validation("A folder cannot be copied into itself"));
            }
            if dst_fs.join(&into, &name) == from && spec.policy == Policy::Overwrite {
                return Err(AppError::validation("The source and destination are the same"));
            }
        }
        // A link the user picked by hand is followed; links found inside a folder are copied as links.
        let src = if src.kind == Kind::Symlink {
            Entry { path: src.path, ..src_fs.stat(&spec.src_path).await? }
        } else {
            src
        };
        match src.kind {
            Kind::File => {
                job.files_total.store(1, Relaxed);
                job.bytes_total.store(src.size, Relaxed);
                job.m.lock().unwrap().current = name;
                let r = copy_file(CopyJob {
                    src_fs: &src_fs,
                    src: &src,
                    dst_fs: &dst_fs,
                    dst: &dst_root,
                    origin: &origin,
                    policy: spec.policy,
                    done: &job.bytes_done,
                    cancel,
                })
                .await?;
                if r == Copied::Skipped {
                    job.skipped.store(1, Relaxed);
                }
                job.files_done.store(1, Relaxed);
                return Ok(());
            }
            Kind::Dir => {}
            _ => return Err(AppError::new(ErrorKind::Unsupported, "Only files and folders can be transferred")),
        }

        let exclude = Exclusions::new(&self.core.db.settings().transfer_exclusions)?;
        if dst_fs.lstat_opt(&dst_root).await?.is_some() {
            match spec.policy {
                Policy::Fail => {
                    return Err(AppError::new(ErrorKind::Conflict, format!("{dst_root} already exists")));
                }
                Policy::Rename => dst_root = free_name(&dst_fs, &dst_root).await?,
                // Folders merge; the policy then applies to each file inside.
                Policy::Overwrite | Policy::Skip => {}
            }
        }
        job.m.lock().unwrap().current = "Reading the folder…".into();
        let items = walk(&src_fs, &src.path, Some(&exclude), cancel).await?;
        let (mut files, mut links) = (Vec::new(), Vec::new());
        dst_fs.ensure_real_dir(&dst_root).await?;
        for i in &items {
            match i.entry.kind {
                Kind::Dir => {
                    if cancel.is_cancelled() {
                        return Err(AppError::cancelled());
                    }
                    dst_fs.ensure_real_dir(&dst_fs.join(&dst_root, &i.rel)).await?;
                }
                Kind::File => files.push(i),
                Kind::Symlink => links.push(i),
                Kind::Other => {
                    job.skipped.fetch_add(1, Relaxed);
                }
            }
        }
        job.files_total.store((files.len() + links.len()) as u64, Relaxed);
        job.bytes_total.store(files.iter().map(|f| f.entry.size).sum(), Relaxed);

        let failures: Mutex<Vec<String>> = Mutex::default();
        let fatal: Mutex<Option<AppError>> = Mutex::default();
        let stop = cancel.child_token();
        futures::stream::iter(files)
            .for_each_concurrent(FILES_PER_JOB, |item| {
                let (src_fs, dst_fs, dst_root, origin) = (&src_fs, &dst_fs, &dst_root, &origin);
                let (failures, fatal, stop) = (&failures, &fatal, &stop);
                async move {
                    if stop.is_cancelled() {
                        return;
                    }
                    job.m.lock().unwrap().current = item.rel.clone();
                    let result = copy_file(CopyJob {
                        src_fs,
                        src: &item.entry,
                        dst_fs,
                        dst: &dst_fs.join(dst_root, &item.rel),
                        origin,
                        policy: spec.policy,
                        done: &job.bytes_done,
                        cancel: stop,
                    })
                    .await;
                    match result {
                        Ok(Copied::Done) => {
                            job.files_done.fetch_add(1, Relaxed);
                        }
                        Ok(Copied::Skipped) => {
                            job.files_done.fetch_add(1, Relaxed);
                            job.skipped.fetch_add(1, Relaxed);
                            job.bytes_total.fetch_sub(item.entry.size, Relaxed);
                        }
                        Err(e) if matches!(e.kind, ErrorKind::Cancelled | ErrorKind::Network) => {
                            fatal.lock().unwrap().get_or_insert(e);
                            stop.cancel();
                        }
                        Err(e) => {
                            let mut f = failures.lock().unwrap();
                            if f.len() < 1000 {
                                f.push(format!("{}: {}", item.rel, e.message));
                            }
                        }
                    }
                }
            })
            .await;
        if cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        if let Some(e) = fatal.lock().unwrap().take() {
            return Err(e);
        }
        // Links go last, so nothing in this transfer can be written through one of them.
        for l in links {
            let Some(target) = &l.entry.link_target else { continue };
            let path = dst_fs.join(&dst_root, &l.rel);
            if dst_fs.lstat_opt(&path).await?.is_some() {
                job.skipped.fetch_add(1, Relaxed);
            } else if let Err(e) = dst_fs.symlink(&path, target).await {
                failures.lock().unwrap().push(format!("{}: {}", l.rel, e.message));
                continue;
            }
            job.files_done.fetch_add(1, Relaxed);
        }
        let failures = failures.into_inner().unwrap();
        match failures.first() {
            None => Ok(()),
            Some(first) => Err(AppError::new(
                ErrorKind::Io,
                format!("{} item(s) could not be copied. First: {first}", failures.len()),
            )),
        }
    }

    pub fn list(&self) -> Vec<JobView> {
        let mut v: Vec<_> = self.jobs.lock().unwrap().values().map(|j| j.view()).collect();
        v.sort_by_key(|j| j.order);
        v
    }

    fn get(&self, id: &str) -> Result<Arc<Job>> {
        self.jobs.lock().unwrap().get(id).cloned().ok_or_else(|| AppError::not_found("This transfer no longer exists"))
    }

    pub fn cancel(self: &Arc<Self>, id: &str) -> Result<()> {
        let job = self.get(id)?;
        {
            let mut m = job.m.lock().unwrap();
            m.cancel.cancel();
            if m.status == Status::Queued {
                m.status = Status::Cancelled;
            }
        }
        self.core.emit("transfer", job.view());
        Ok(())
    }

    pub fn retry(self: &Arc<Self>, id: &str) -> Result<()> {
        let job = self.get(id)?;
        {
            let mut m = job.m.lock().unwrap();
            if !matches!(m.status, Status::Failed | Status::Cancelled) {
                return Err(AppError::validation("Only failed or cancelled transfers can be retried"));
            }
            m.status = Status::Queued;
            m.error = None;
            m.cancel = CancellationToken::new();
        }
        for c in [&job.bytes_done, &job.bytes_total, &job.files_done, &job.files_total, &job.skipped] {
            c.store(0, Relaxed);
        }
        self.core.emit("transfer", job.view());
        self.pump();
        Ok(())
    }

    pub fn clear_finished(&self) {
        self.jobs.lock().unwrap().retain(|_, j| matches!(j.m.lock().unwrap().status, Status::Queued | Status::Running));
    }

    pub fn cancel_all(self: &Arc<Self>) {
        let ids: Vec<_> = self.jobs.lock().unwrap().keys().cloned().collect();
        for id in ids {
            let _ = self.cancel(&id);
        }
    }

    pub async fn wait(&self, id: &str) -> Result<JobView> {
        loop {
            let v = self.get(id)?.view();
            if !matches!(v.status, Status::Queued | Status::Running) {
                return Ok(v);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
