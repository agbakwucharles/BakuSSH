mod common;
use bakussh_lib::{
    error::ErrorKind,
    fs::{Fs, Kind},
    ssh::Session,
    sync::{Action, Direction, Resolution, SyncManager, SyncOptions},
    transfer::{Policy, Spec, Status, TransferManager},
};
use common::*;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

struct Ctx {
    _srv: Server,
    env: Env,
    s: Arc<Session>,
    fs: Fs,
    remote: String,
    t: Arc<TransferManager>,
}

async fn ctx() -> Ctx {
    let srv = Server::start();
    let env = Env::new();
    let s = env.connect(&srv.profile()).await;
    let remote = remote_tmp(&s).await;
    let fs = Fs::Remote(s.sftp().await.unwrap());
    let t = TransferManager::new(env.core.clone(), env.sessions.clone());
    Ctx { _srv: srv, env, s, fs, remote, t }
}

impl Ctx {
    async fn done(self) {
        self.fs.remove_tree(&self.remote, &CancellationToken::new()).await.unwrap();
    }
    fn up(&self, from: &str, policy: Policy) -> Spec {
        Spec {
            src_session: None,
            src_path: from.into(),
            dst_session: Some(self.s.id.clone()),
            dst_dir: self.remote.clone(),
            policy,
        }
    }
    fn down(&self, rel: &str, to: &str, policy: Policy) -> Spec {
        Spec {
            src_session: Some(self.s.id.clone()),
            src_path: format!("{}/{rel}", self.remote),
            dst_session: None,
            dst_dir: to.into(),
            policy,
        }
    }
    async fn run(&self, spec: Spec) -> bakussh_lib::transfer::JobView {
        let id = self.t.enqueue(vec![spec]).unwrap().remove(0);
        tokio::time::timeout(Duration::from_secs(60), self.t.wait(&id)).await.unwrap().unwrap()
    }
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_file_operations() {
    let c = ctx().await;
    let p = |s: &str| format!("{}/{s}", c.remote);
    c.fs.mkdir(&p("dir")).await.unwrap();
    assert_eq!(c.fs.mkdir(&p("dir")).await.unwrap_err().kind, ErrorKind::Conflict);
    c.fs.create_file(&p("dir/ä 'q' $x")).await.unwrap();
    assert_eq!(c.fs.create_file(&p("dir/ä 'q' $x")).await.unwrap_err().kind, ErrorKind::Conflict);
    c.fs.write_all(&p("note"), b"one").await.unwrap();
    c.fs.chmod(&p("note"), 0o640).await.unwrap();
    let e = c.fs.write_all(&p("note"), b"two two").await.unwrap();
    assert_eq!((e.mode, e.size), (Some(0o640), 7), "saving keeps the mode");
    assert_eq!(c.fs.read_limited(&p("note"), 3).await.unwrap(), (b"two".to_vec(), true));

    c.fs.symlink(&p("link"), "note").await.unwrap();
    c.fs.symlink(&p("dirlink"), "dir").await.unwrap();
    let list = c.fs.list(&c.remote).await.unwrap();
    let get = |n: &str| list.iter().find(|e| e.name == n).unwrap();
    assert_eq!(get("link").kind, Kind::Symlink);
    assert_eq!(get("link").link_target.as_deref(), Some("note"));
    assert!(get("dirlink").target_is_dir && !get("link").target_is_dir);
    // Saving through a link updates the target and keeps the link.
    c.fs.write_all(&p("link"), b"three").await.unwrap();
    assert_eq!(c.fs.lstat(&p("link")).await.unwrap().kind, Kind::Symlink);
    assert_eq!(c.fs.read_limited(&p("note"), 9).await.unwrap().0, b"three");

    assert_eq!(c.fs.rename(&p("note"), &p("dir")).await.unwrap_err().kind, ErrorKind::Conflict);
    c.fs.rename(&p("note"), &p("dir/moved")).await.unwrap();
    assert_eq!(c.fs.lstat(&p("note")).await.unwrap_err().kind, ErrorKind::NotFound);
    let found = bakussh_lib::fs::search(&c.fs, &c.remote, "MOVE", &CancellationToken::new()).await.unwrap();
    assert_eq!(found.entries.len(), 1);

    c.fs.chmod(&p("dir"), 0o000).await.unwrap();
    let locked = c.fs.list(&p("dir")).await;
    c.fs.chmod(&p("dir"), 0o755).await.unwrap();
    assert!(matches!(locked, Err(e) if e.kind == ErrorKind::Permission));
    c.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn large_file_round_trip_and_policies() {
    let c = ctx().await;
    let data = noise(24 * 1024 * 1024 + 17);
    std::fs::write(c.env.path("big.bin"), &data).unwrap();
    let v = c.run(c.up(&c.env.path("big.bin"), Policy::Fail)).await;
    assert_eq!((v.status, v.bytes_done), (Status::Done, data.len() as u64), "{:?}", v.error);
    std::fs::create_dir(c.env.path("back")).unwrap();
    let v = c.run(c.down("big.bin", &c.env.path("back"), Policy::Fail)).await;
    assert_eq!(v.status, Status::Done, "{:?}", v.error);
    assert!(std::fs::read(c.env.path("back/big.bin")).unwrap() == data, "content survives a round trip");

    let spec = || c.down("big.bin", &c.env.path("back"), Policy::Fail);
    assert_eq!(c.t.conflicts(&[spec()]).await.unwrap(), ["big.bin"]);
    assert_eq!(c.run(spec()).await.status, Status::Failed);
    std::fs::write(c.env.path("back/big.bin"), "mine").unwrap();
    let v = c.run(Spec { policy: Policy::Skip, ..spec() }).await;
    assert_eq!((v.status, v.skipped), (Status::Done, 1));
    assert_eq!(std::fs::read(c.env.path("back/big.bin")).unwrap(), b"mine");
    c.run(Spec { policy: Policy::Rename, ..spec() }).await;
    assert_eq!(std::fs::metadata(c.env.path("back/big (1).bin")).unwrap().len(), data.len() as u64);
    c.run(Spec { policy: Policy::Overwrite, ..spec() }).await;
    assert_eq!(std::fs::metadata(c.env.path("back/big.bin")).unwrap().len(), data.len() as u64);

    // Server to server, relayed through this process.
    c.fs.mkdir(&format!("{}/copy", c.remote)).await.unwrap();
    let relay = Spec {
        src_session: Some(c.s.id.clone()),
        src_path: format!("{}/big.bin", c.remote),
        dst_session: Some(c.s.id.clone()),
        dst_dir: format!("{}/copy", c.remote),
        policy: Policy::Fail,
    };
    let v = c.run(relay).await;
    assert_eq!((v.kind, v.status), ("relay", Status::Done), "{:?}", v.error);
    assert_eq!(c.env.core.db.transfers().unwrap().len(), 7);
    c.done().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn directories_keep_links_and_never_write_through_them() {
    let c = ctx().await;
    let l = |s: &str| c.env.path(s);
    std::fs::create_dir_all(l("tree/a/b")).unwrap();
    std::fs::create_dir_all(l("tree/node_modules/x")).unwrap();
    for i in 0..60 {
        std::fs::write(l(&format!("tree/a/f{i}")), noise(i * 37)).unwrap();
    }
    std::fs::write(l("tree/a/b/deep"), "deep").unwrap();
    std::os::unix::fs::symlink("a/b/deep", l("tree/link")).unwrap();
    std::os::unix::fs::symlink(".", l("tree/loop")).unwrap();
    let mut settings = c.env.core.db.settings();
    settings.transfer_exclusions = vec!["node_modules".into()];
    c.env.core.db.save_settings(&settings).unwrap();
    let v = c.run(c.up(&l("tree"), Policy::Fail)).await;
    assert_eq!((v.status, v.files_done), (Status::Done, 63), "{:?}", v.error);
    let e = c.fs.lstat(&format!("{}/tree/link", c.remote)).await.unwrap();
    assert_eq!(e.link_target.as_deref(), Some("a/b/deep"));
    assert!(c.fs.lstat_opt(&format!("{}/tree/node_modules", c.remote)).await.unwrap().is_none());

    // The destination already has a link where the transfer needs a folder.
    std::fs::create_dir_all(l("down/tree")).unwrap();
    std::fs::create_dir(l("outside")).unwrap();
    std::os::unix::fs::symlink(l("outside"), l("down/tree/a")).unwrap();
    let v = c.run(c.down("tree", &l("down"), Policy::Overwrite)).await;
    assert_eq!(v.status, Status::Failed);
    assert_eq!(std::fs::read_dir(l("outside")).unwrap().count(), 0);

    std::fs::remove_file(l("down/tree/a")).unwrap();
    let v = c.run(c.down("tree", &l("down"), Policy::Overwrite)).await;
    assert_eq!(v.status, Status::Done, "{:?}", v.error);
    assert_eq!(std::fs::read(l("down/tree/a/f59")).unwrap(), noise(59 * 37));

    let into_self = Spec { dst_dir: l("tree/a"), dst_session: None, ..c.up(&l("tree"), Policy::Fail) };
    assert_eq!(c.run(into_self).await.status, Status::Failed);
    c.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_cleans_up_and_failure_resumes() {
    let c = ctx().await;
    // A sparse file is large to transfer but instant to create.
    let big = std::fs::File::create(c.env.path("huge")).unwrap();
    big.set_len(4 * 1024 * 1024 * 1024).unwrap();
    let id = c.t.enqueue(vec![c.up(&c.env.path("huge"), Policy::Fail)]).unwrap().remove(0);
    let moving = || c.t.list().iter().any(|j| j.id == id && j.bytes_done > 0);
    for _ in 0..500 {
        if moving() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    c.t.cancel(&id).unwrap();
    let v = tokio::time::timeout(Duration::from_secs(8), c.t.wait(&id)).await.unwrap().unwrap();
    assert_eq!(v.status, Status::Cancelled);
    assert!(c.fs.list(&c.remote).await.unwrap().is_empty(), "no partial file is left after a cancel");

    // An interrupted download leaves a partial file. Rebuild that state, then check the resume.
    let data = noise(6 * 1024 * 1024);
    c.fs.write_all(&format!("{}/f", c.remote), &data).await.unwrap();
    std::fs::create_dir(c.env.path("d")).unwrap();
    let _ = c.run(c.down("f", &c.env.path("d"), Policy::Fail)).await;
    assert!(std::fs::read(c.env.path("d/f")).unwrap() == data);
    c.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn partial_files_resume_only_for_the_same_source() {
    use bakussh_lib::transfer::{Copied, CopyJob, copy_file};
    use std::sync::atomic::AtomicU64;
    let c = ctx().await;
    let data = noise(5 * 1024 * 1024);
    let (src, dst) = (c.env.path("src"), format!("{}/dst", c.remote));
    std::fs::write(&src, &data).unwrap();
    let mut meta = Fs::Local.lstat(&src).await.unwrap();
    // Claiming a larger size makes the copy fail at the end, as a dropped connection would.
    let real = meta.size;
    let done = AtomicU64::new(0);
    let cancel = CancellationToken::new();
    macro_rules! copy {
        ($m:expr) => {
            copy_file(CopyJob {
                src_fs: &Fs::Local,
                src: $m,
                dst_fs: &c.fs,
                dst: &dst,
                origin: "",
                policy: Policy::Fail,
                done: &done,
                cancel: &cancel,
            })
            .await
        };
    }
    meta.size = real + 1;
    assert!(copy!(&meta).is_err());
    let parts = c.fs.list(&c.remote).await.unwrap();
    assert_eq!((parts.len(), parts[0].size), (1, real), "the partial file is kept for a retry");
    // Same identity: only the tail is sent again. The file now really has the extra byte.
    let mut longer = data.clone();
    longer.push(9);
    std::fs::write(&src, &longer).unwrap();
    done.store(0, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(copy!(&meta).unwrap(), Copied::Done);
    assert!(c.fs.read_limited(&dst, 1 << 30).await.unwrap().0 == longer);
    assert_eq!(c.fs.list(&c.remote).await.unwrap().len(), 1);
    c.done().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_previews_then_applies_exactly_that() {
    let c = ctx().await;
    let l = |s: &str| c.env.path(&format!("w/{s}"));
    let r = |s: &str| format!("{}/{s}", c.remote);
    std::fs::create_dir_all(l("src/node_modules")).unwrap();
    std::fs::write(l("src/a"), "a").unwrap();
    std::fs::write(l("src/node_modules/x"), "x").unwrap();
    std::fs::write(l(".env"), "KEY=1").unwrap();
    c.fs.write_all(&r("extra"), b"extra").await.unwrap();
    let m = SyncManager::new(c.env.core.clone(), c.env.sessions.clone());
    let none = HashMap::new();
    let mut o = SyncOptions { exclude: vec!["node_modules".into(), ".env".into()], ..Default::default() };
    let root = c.env.path("w");

    let plan = m.compare("t", &c.s.id, &root, &c.remote, &o).await.unwrap();
    assert_eq!((plan.items.len(), plan.extra), (2, 1));
    assert!(c.fs.lstat_opt(&r("src")).await.unwrap().is_none(), "a preview changes nothing");
    let rep = m.execute(&plan.id, &none, true).await.unwrap();
    assert_eq!((rep.uploaded, rep.deleted, rep.failures.len()), (2, 0, 0));
    assert!(c.fs.lstat_opt(&r(".env")).await.unwrap().is_none());
    assert!(m.execute(&plan.id, &none, true).await.is_err(), "a preview runs once");

    // Deletion needs both the option and the confirmation.
    o.delete = true;
    let plan = m.compare("t", &c.s.id, &root, &c.remote, &o).await.unwrap();
    assert_eq!(plan.items.len(), 1, "{:?}", plan.items);
    m.execute(&plan.id, &none, false).await.unwrap();
    assert!(c.fs.lstat_opt(&r("extra")).await.unwrap().is_some());
    let plan = m.compare("t", &c.s.id, &root, &c.remote, &o).await.unwrap();
    // Something edited after the preview is never deleted.
    c.fs.write_all(&r("extra"), b"edited since").await.unwrap();
    let rep = m.execute(&plan.id, &none, true).await.unwrap();
    assert_eq!((rep.deleted, rep.failures.len()), (0, 1));
    let plan = m.compare("t", &c.s.id, &root, &c.remote, &o).await.unwrap();
    assert_eq!(m.execute(&plan.id, &none, true).await.unwrap().deleted, 1);

    // Two-way: edit both sides, then resolve the conflict.
    o.direction = Direction::Both;
    let plan = m.compare("t", &c.s.id, &root, &c.remote, &o).await.unwrap();
    assert!(plan.items.is_empty(), "{:?}", plan.items);
    m.execute(&plan.id, &none, false).await.unwrap();
    std::fs::write(l("src/a"), "local edit").unwrap();
    c.fs.write_all(&r("src/a"), b"remote").await.unwrap();
    let plan = m.compare("t", &c.s.id, &root, &c.remote, &o).await.unwrap();
    assert_eq!(plan.items[0].action, Action::Conflict);
    let pick = HashMap::from([("src/a".to_string(), Resolution::KeepLocal)]);
    assert_eq!(m.execute(&plan.id, &pick, false).await.unwrap().uploaded, 1);
    assert_eq!(c.fs.read_limited(&r("src/a"), 99).await.unwrap().0, b"local edit");

    // Checksum mode sees a change that size and time hide.
    let before = c.fs.lstat(&r("src/a")).await.unwrap().mtime.unwrap();
    c.fs.write_all(&r("src/a"), b"LOCAL EDIT").await.unwrap();
    c.fs.set_mtime(&r("src/a"), before).await.unwrap();
    o.direction = Direction::Upload;
    assert_eq!(m.compare("t", &c.s.id, &root, &c.remote, &o).await.unwrap().items.len(), 0);
    o.checksum = true;
    assert_eq!(m.compare("t", &c.s.id, &root, &c.remote, &o).await.unwrap().items.len(), 1);
    c.done().await;
}
