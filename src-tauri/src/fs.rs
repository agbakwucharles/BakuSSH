//! One filesystem interface over local disks and SFTP. Paths are plain strings: POSIX for
//! remote, native for local.

use crate::error::{AppError, ErrorKind, Result};
use futures::StreamExt;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use russh_sftp::{
    client::SftpSession,
    protocol::{FileAttributes, OpenFlags},
};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

pub type Reader = Box<dyn AsyncRead + Send + Unpin>;
pub type Writer = Box<dyn AsyncWrite + Send + Unpin>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    pub mtime: Option<i64>,
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    pub link_target: Option<String>,
    /// For links: whether the target is a directory.
    pub target_is_dir: bool,
}

#[derive(Debug, Clone)]
pub struct WalkItem {
    /// Relative path, always with `/`.
    pub rel: String,
    pub entry: Entry,
}

#[derive(Clone)]
pub enum Fs {
    Local,
    Remote(Arc<SftpSession>),
}

/// A single path component supplied by a user or a server.
pub fn validate_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\0'])
        || (cfg!(windows) && name.contains(['\\', ':']));
    if bad {
        return Err(AppError::validation(format!("\"{}\" is not a valid file name", name.escape_debug())));
    }
    Ok(())
}

/// Refuse to delete or replace a filesystem root.
pub fn guard_destructive(path: &str) -> Result<()> {
    let p = Path::new(path);
    let depth = p.components().filter(|c| matches!(c, std::path::Component::Normal(_))).count();
    if depth == 0 || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(AppError::validation("Refusing to modify this path"));
    }
    Ok(())
}

pub struct Exclusions {
    names: GlobSet,
    paths: GlobSet,
}

impl Exclusions {
    /// A pattern without `/` matches any file or folder name; one with `/` matches from the root.
    pub fn new(patterns: &[String]) -> Result<Self> {
        let (mut names, mut paths) = (GlobSetBuilder::new(), GlobSetBuilder::new());
        for raw in patterns {
            let p = raw.trim().trim_end_matches('/');
            if p.is_empty() {
                continue;
            }
            let glob = GlobBuilder::new(p.trim_start_matches('/'))
                .literal_separator(true)
                .build()
                .map_err(|e| AppError::validation(format!("Invalid exclusion \"{raw}\": {e}")))?;
            if p.contains('/') { &mut paths } else { &mut names }.add(glob);
        }
        let build = |b: GlobSetBuilder| b.build().map_err(|e| AppError::validation(e.to_string()));
        Ok(Self { names: build(names)?, paths: build(paths)? })
    }
    pub fn matches(&self, rel: &str) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        self.names.is_match(name) || self.paths.is_match(rel)
    }
}

fn from_attrs(name: String, path: String, a: &FileAttributes) -> Entry {
    let kind = if a.is_symlink() {
        Kind::Symlink
    } else if a.is_dir() {
        Kind::Dir
    } else if a.is_regular() || a.permissions.is_none() {
        Kind::File
    } else {
        Kind::Other
    };
    Entry {
        name,
        path,
        kind,
        size: a.size.unwrap_or(0),
        mtime: a.mtime.map(i64::from),
        mode: a.permissions.map(|p| p & 0o7777),
        uid: a.uid,
        gid: a.gid,
        owner: a.user.clone(),
        group: a.group.clone(),
        link_target: None,
        target_is_dir: false,
    }
}

fn from_local(name: String, path: &Path, m: &std::fs::Metadata) -> Entry {
    let ft = m.file_type();
    let kind = if ft.is_symlink() {
        Kind::Symlink
    } else if ft.is_dir() {
        Kind::Dir
    } else if ft.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    #[cfg(unix)]
    let (mode, uid, gid) = {
        use std::os::unix::fs::MetadataExt;
        (Some(m.mode() & 0o7777), Some(m.uid()), Some(m.gid()))
    };
    #[cfg(not(unix))]
    let (mode, uid, gid) = (None, None, None);
    let link = ft.is_symlink();
    Entry {
        name,
        path: path.to_string_lossy().into_owned(),
        kind,
        size: m.len(),
        mtime: m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64),
        mode,
        uid,
        gid,
        owner: None,
        group: None,
        link_target: link.then(|| std::fs::read_link(path).ok()).flatten().map(|t| t.to_string_lossy().into_owned()),
        target_is_dir: link && path.is_dir(),
    }
}

pub fn base_name(path: &str) -> String {
    path.trim_end_matches(['/', if cfg!(windows) { '\\' } else { '/' }])
        .rsplit(['/', if cfg!(windows) { '\\' } else { '/' }])
        .next()
        .unwrap_or("")
        .to_string()
}

impl Fs {
    pub fn is_local(&self) -> bool {
        matches!(self, Fs::Local)
    }

    pub fn join(&self, dir: &str, rel: &str) -> String {
        match self {
            Fs::Local => {
                let mut p = PathBuf::from(dir);
                p.extend(rel.split('/'));
                p.to_string_lossy().into_owned()
            }
            Fs::Remote(_) if dir.ends_with('/') => format!("{dir}{rel}"),
            Fs::Remote(_) => format!("{dir}/{rel}"),
        }
    }

    pub fn parent(&self, path: &str) -> String {
        match self {
            Fs::Local => {
                Path::new(path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| path.into())
            }
            Fs::Remote(_) => match path.trim_end_matches('/').rfind('/') {
                Some(0) | None => "/".into(),
                Some(i) => path[..i].into(),
            },
        }
    }

    pub async fn home(&self) -> Result<String> {
        match self {
            Fs::Local => Ok(std::env::home_dir().unwrap_or_else(|| PathBuf::from("/")).to_string_lossy().into_owned()),
            Fs::Remote(s) => Ok(s.canonicalize(".").await?),
        }
    }

    pub async fn canonicalize(&self, path: &str) -> Result<String> {
        match self {
            Fs::Local => Ok(tokio::fs::canonicalize(path).await?.to_string_lossy().into_owned()),
            Fs::Remote(s) => Ok(s.canonicalize(path).await?),
        }
    }

    pub async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        match self {
            Fs::Local => {
                let path = path.to_string();
                tokio::task::spawn_blocking(move || {
                    let mut out = Vec::new();
                    for e in std::fs::read_dir(&path)? {
                        let e = e?;
                        // A file deleted while listing is simply left out.
                        if let Ok(m) = e.metadata() {
                            out.push(from_local(e.file_name().to_string_lossy().into_owned(), &e.path(), &m));
                        }
                    }
                    Ok(out)
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?
            }
            Fs::Remote(s) => {
                let entries: Vec<Entry> = s
                    .read_dir(path)
                    .await?
                    // A hostile server could return names that escape the folder.
                    .filter(|e| validate_name(&e.file_name()).is_ok())
                    .map(|e| {
                        let name = e.file_name();
                        let full = self.join(path, &name);
                        from_attrs(name, full, &e.metadata())
                    })
                    .collect();
                Ok(futures::stream::iter(entries)
                    .map(|mut e| async move {
                        if e.kind == Kind::Symlink {
                            e.link_target = s.read_link(&e.path).await.ok();
                            e.target_is_dir = s.metadata(&e.path).await.is_ok_and(|m| m.is_dir());
                        }
                        e
                    })
                    .buffered(16)
                    .collect()
                    .await)
            }
        }
    }

    /// Metadata of the path itself; links are not followed.
    pub async fn lstat(&self, path: &str) -> Result<Entry> {
        match self {
            Fs::Local => {
                let m = tokio::fs::symlink_metadata(path).await?;
                Ok(from_local(base_name(path), Path::new(path), &m))
            }
            Fs::Remote(s) => {
                let a = s.symlink_metadata(path).await?;
                let mut e = from_attrs(base_name(path), path.into(), &a);
                if e.kind == Kind::Symlink {
                    e.link_target = s.read_link(path).await.ok();
                }
                Ok(e)
            }
        }
    }

    pub async fn stat(&self, path: &str) -> Result<Entry> {
        match self {
            Fs::Local => {
                let m = tokio::fs::metadata(path).await?;
                Ok(from_local(base_name(path), Path::new(path), &m))
            }
            Fs::Remote(s) => Ok(from_attrs(base_name(path), path.into(), &s.metadata(path).await?)),
        }
    }

    pub async fn lstat_opt(&self, path: &str) -> Result<Option<Entry>> {
        match self.lstat(path).await {
            Ok(e) => Ok(Some(e)),
            Err(e) if e.kind == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        match self {
            Fs::Local => tokio::fs::create_dir(path).await?,
            Fs::Remote(s) => {
                if let Err(e) = s.create_dir(path).await {
                    // SFTP v3 reports "already exists" as a bare failure.
                    if self.lstat_opt(path).await?.is_some() {
                        return Err(AppError::new(ErrorKind::Conflict, format!("{path} already exists")));
                    }
                    return Err(e.into());
                }
            }
        }
        Ok(())
    }

    /// Make sure a real directory (not a link to one) exists here.
    pub async fn ensure_real_dir(&self, path: &str) -> Result<()> {
        match self.lstat_opt(path).await? {
            Some(e) if e.kind == Kind::Dir => Ok(()),
            Some(_) => Err(AppError::new(ErrorKind::Conflict, format!("{path} exists and is not a folder"))),
            None => match self.mkdir(path).await {
                Err(e) if e.kind == ErrorKind::Conflict => Ok(()),
                r => r,
            },
        }
    }

    pub async fn create_file(&self, path: &str) -> Result<()> {
        match self {
            Fs::Local => {
                tokio::fs::OpenOptions::new().write(true).create_new(true).open(path).await?;
            }
            Fs::Remote(s) => {
                if self.lstat_opt(path).await?.is_some() {
                    return Err(AppError::new(ErrorKind::Conflict, format!("{path} already exists")));
                }
                let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
                s.open_with_flags(path, flags).await?.close().await?;
            }
        }
        Ok(())
    }

    /// Rename without replacing anything.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        guard_destructive(from)?;
        if self.lstat_opt(to).await?.is_some() {
            // Changing only the case of a name on a case-insensitive disk is still a rename.
            if !(self.is_local() && from.to_lowercase() == to.to_lowercase()) {
                return Err(AppError::new(ErrorKind::Conflict, format!("{to} already exists")));
            }
        }
        match self {
            Fs::Local => tokio::fs::rename(from, to).await?,
            Fs::Remote(s) => s.rename(from, to).await?,
        }
        Ok(())
    }

    /// Atomically move a finished temporary file over its destination.
    pub async fn replace(&self, from: &str, to: &str) -> Result<()> {
        match self {
            Fs::Local => tokio::fs::rename(from, to).await?,
            Fs::Remote(s) => {
                if !s.posix_rename(from, to).await? {
                    if self.lstat_opt(to).await?.is_some() {
                        s.remove_file(to).await?;
                    }
                    s.rename(from, to).await?;
                }
            }
        }
        Ok(())
    }

    pub async fn remove_file(&self, path: &str) -> Result<()> {
        guard_destructive(path)?;
        match self {
            Fs::Local => tokio::fs::remove_file(path).await?,
            Fs::Remote(s) => s.remove_file(path).await?,
        }
        Ok(())
    }

    /// Removes an empty directory only.
    pub async fn remove_dir(&self, path: &str) -> Result<()> {
        guard_destructive(path)?;
        match self {
            Fs::Local => tokio::fs::remove_dir(path).await?,
            Fs::Remote(s) => s.remove_dir(path).await?,
        }
        Ok(())
    }

    /// Delete a file, link or whole tree. Links are removed, never followed. Returns the count.
    pub async fn remove_tree(&self, path: &str, cancel: &CancellationToken) -> Result<u64> {
        guard_destructive(path)?;
        if self.lstat(path).await?.kind != Kind::Dir {
            self.remove_file(path).await?;
            return Ok(1);
        }
        let mut items = walk(self, path, None, cancel).await?;
        let count = items.len() as u64 + 1;
        // Parents come before children in a walk, so the reverse order empties folders first.
        items.reverse();
        for i in items {
            if cancel.is_cancelled() {
                return Err(AppError::cancelled());
            }
            if i.entry.kind == Kind::Dir {
                self.remove_dir(&i.entry.path).await?;
            } else {
                self.remove_file(&i.entry.path).await?;
            }
        }
        self.remove_dir(path).await?;
        Ok(count)
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        if mode > 0o7777 {
            return Err(AppError::validation("Invalid permission bits"));
        }
        match self {
            #[cfg(unix)]
            Fs::Local => {
                use std::os::unix::fs::PermissionsExt;
                tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).await?;
            }
            #[cfg(not(unix))]
            Fs::Local => {
                return Err(AppError::new(ErrorKind::Unsupported, "Unix permissions are not available here"));
            }
            Fs::Remote(s) => {
                let mut a = FileAttributes::empty();
                a.permissions = Some(mode);
                s.set_metadata(path, a).await?;
            }
        }
        Ok(())
    }

    pub async fn set_mtime(&self, path: &str, mtime: i64) -> Result<()> {
        match self {
            Fs::Local => {
                let path = path.to_string();
                tokio::task::spawn_blocking(move || {
                    let t = UNIX_EPOCH + Duration::from_secs(mtime.max(0) as u64);
                    std::fs::OpenOptions::new().write(true).open(path)?.set_modified(t)
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))??;
            }
            Fs::Remote(s) => {
                let mut a = FileAttributes::empty();
                a.mtime = u32::try_from(mtime).ok();
                a.atime = a.mtime;
                s.set_metadata(path, a).await?;
            }
        }
        Ok(())
    }

    pub async fn symlink(&self, link: &str, target: &str) -> Result<()> {
        match self {
            #[cfg(unix)]
            Fs::Local => tokio::fs::symlink(target, link).await?,
            #[cfg(not(unix))]
            Fs::Local => {
                return Err(AppError::new(ErrorKind::Unsupported, "Links are not copied on Windows"));
            }
            // OpenSSH's server takes these two arguments in the opposite order to the draft.
            Fs::Remote(s) => s.symlink(target, link).await?,
        }
        Ok(())
    }

    pub async fn open_read(&self, path: &str, offset: u64) -> Result<Reader> {
        Ok(match self {
            Fs::Local => {
                let mut f = tokio::fs::File::open(path).await?;
                f.seek(std::io::SeekFrom::Start(offset)).await?;
                Box::new(f)
            }
            Fs::Remote(s) => {
                let mut f = s.open(path).await?;
                f.seek(std::io::SeekFrom::Start(offset)).await?;
                Box::new(f)
            }
        })
    }

    /// Open for writing at `offset`; an offset of 0 truncates.
    pub async fn open_write(&self, path: &str, offset: u64) -> Result<Writer> {
        Ok(match self {
            Fs::Local => {
                let mut o = tokio::fs::OpenOptions::new();
                o.write(true).create(true).truncate(offset == 0);
                #[cfg(unix)]
                o.mode(0o600);
                let mut f = o.open(path).await?;
                f.seek(std::io::SeekFrom::Start(offset)).await?;
                Box::new(f)
            }
            Fs::Remote(s) => {
                let mut flags = OpenFlags::CREATE | OpenFlags::WRITE;
                if offset == 0 {
                    flags |= OpenFlags::TRUNCATE;
                }
                let mut f = s.open_with_flags(path, flags).await?;
                f.seek(std::io::SeekFrom::Start(offset)).await?;
                Box::new(f)
            }
        })
    }

    /// Read at most `max` bytes. The flag says whether there was more.
    pub async fn read_limited(&self, path: &str, max: u64) -> Result<(Vec<u8>, bool)> {
        if self.stat(path).await?.kind == Kind::Dir {
            return Err(AppError::validation("This is a folder"));
        }
        let mut buf = Vec::new();
        self.open_read(path, 0).await?.take(max + 1).read_to_end(&mut buf).await?;
        let more = buf.len() as u64 > max;
        buf.truncate(max as usize);
        Ok((buf, more))
    }

    /// Save edited content. Plain files owned by the same user are replaced atomically; anything
    /// else is written in place so ownership and links survive.
    pub async fn write_all(&self, path: &str, data: &[u8]) -> Result<Entry> {
        let before = self.lstat_opt(path).await?;
        let tmp = format!("{path}.bakussh-{}", &crate::models::new_id()[..8]);
        let atomic = async {
            let Some(old) = before.as_ref().filter(|e| e.kind == Kind::File) else {
                return Ok(false);
            };
            if self.put(&tmp, data).await.is_err() {
                return Ok(false);
            }
            let new = self.lstat(&tmp).await?;
            if (new.uid, new.gid) != (old.uid, old.gid) {
                return Ok(false);
            }
            if let Some(mode) = old.mode {
                self.chmod(&tmp, mode).await?;
            }
            self.replace(&tmp, path).await?;
            Ok::<bool, AppError>(true)
        }
        .await;
        if !matches!(atomic, Ok(true)) {
            let _ = self.remove_file(&tmp).await;
            self.put(path, data).await?;
        }
        self.stat(path).await
    }

    async fn put(&self, path: &str, data: &[u8]) -> Result<()> {
        let mut w = self.open_write(path, 0).await?;
        w.write_all(data).await?;
        w.shutdown().await?;
        Ok(())
    }
}

const MAX_WALK: usize = 500_000;

/// List a tree, parents before children. Links are reported but not followed.
pub async fn walk(
    fs: &Fs,
    root: &str,
    exclude: Option<&Exclusions>,
    cancel: &CancellationToken,
) -> Result<Vec<WalkItem>> {
    let mut out = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        let dir = if rel.is_empty() { root.to_string() } else { fs.join(root, &rel) };
        for entry in fs.list(&dir).await? {
            let child = if rel.is_empty() { entry.name.clone() } else { format!("{rel}/{}", entry.name) };
            if exclude.is_some_and(|x| x.matches(&child)) {
                continue;
            }
            if entry.kind == Kind::Dir {
                stack.push(child.clone());
            }
            out.push(WalkItem { rel: child, entry });
            if out.len() > MAX_WALK {
                return Err(AppError::validation(format!(
                    "This folder holds more than {MAX_WALK} items. Choose a smaller one."
                )));
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

/// Case-insensitive name search below `root`, with bounded work.
pub async fn search(fs: &Fs, root: &str, query: &str, cancel: &CancellationToken) -> Result<SearchResult> {
    let q = query.to_lowercase();
    let mut result = SearchResult { entries: vec![], truncated: false };
    let mut stack = vec![root.to_string()];
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        // Folders without permission are common in a broad search, so they are skipped.
        let Ok(entries) = fs.list(&dir).await else { continue };
        for e in entries {
            seen += 1;
            if e.kind == Kind::Dir {
                stack.push(e.path.clone());
            }
            if e.name.to_lowercase().contains(&q) {
                result.entries.push(e);
            }
            if result.entries.len() >= 500 || seen >= 50_000 {
                result.truncated = true;
                return Ok(result);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_roots_are_guarded() {
        for bad in ["", ".", "..", "a/b", "a\0"] {
            assert!(validate_name(bad).is_err());
        }
        assert!(validate_name("ok .txt").is_ok());
        for bad in ["", "/", "//", ".", "/a/../..", "/a/.."] {
            assert!(guard_destructive(bad).is_err(), "{bad}");
        }
        assert!(guard_destructive("/a").is_ok());
    }

    #[test]
    fn exclusion_patterns() {
        let x = Exclusions::new(&["node_modules".into(), "*.log".into(), "/build".into(), "a/*/c".into()]).unwrap();
        assert!(x.matches("x/node_modules"));
        assert!(x.matches("deep/er/a.log"));
        assert!(x.matches("build"));
        assert!(!x.matches("src/build"));
        assert!(x.matches("a/b/c"));
        assert!(!x.matches("a/b/d/c"));
        assert!(!x.matches("src/main.rs"));
        assert!(Exclusions::new(&["[".into()]).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn deleting_a_tree_does_not_follow_links() {
        let d = tempfile::tempdir().unwrap();
        let p = |s: &str| d.path().join(s).to_string_lossy().into_owned();
        std::fs::create_dir_all(p("tree/sub")).unwrap();
        std::fs::create_dir(p("outside")).unwrap();
        std::fs::write(p("outside/keep"), "x").unwrap();
        std::fs::write(p("tree/sub/f"), "x").unwrap();
        std::os::unix::fs::symlink(p("outside"), p("tree/link")).unwrap();
        let n = Fs::Local.remove_tree(&p("tree"), &CancellationToken::new()).await.unwrap();
        assert_eq!(n, 4);
        assert!(std::path::Path::new(&p("outside/keep")).exists());
        assert!(!std::path::Path::new(&p("tree")).exists());
    }
}
