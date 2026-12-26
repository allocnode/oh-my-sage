use std::{
    fs,
    path::Path,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use mijia_rules::GraphId;
use mijia_service::{
    Error,
    drafts::{Drafts, Reservation, TTL_MS},
    ports::{Clock, Document, IdSource, State},
};
use mijia_state::{FileState, paths::resolve};
use serde_json::{Value, json};
use tempfile::tempdir;
use uuid::Uuid;

#[derive(Default)]
struct Time(AtomicU64);

impl Clock for Time {
    fn millis(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl IdSource for Time {
    fn draft_id(&self) -> Uuid {
        Uuid::new_v4()
    }
    fn graph_id(&self) -> GraphId {
        "1000000000001".parse().unwrap()
    }
}

fn store(root: &Path, clock: &Arc<Time>) -> Drafts {
    Drafts::new(
        Arc::new(FileState::new(root.to_owned())),
        clock.clone(),
        clock.clone(),
    )
}

fn item(id: &str) -> Value {
    json!({"id":id,"type":"onLoad","cfg":{},"props":{},"inputs":{},"outputs":{"output":[]}})
}

#[test]
fn state_paths_are_compatible() {
    let dir = tempdir().unwrap();
    let root = dir.path().to_owned();
    let home = Some(root.as_path());
    assert_eq!(
        resolve(Some(root.clone()), None, None, home, false).unwrap(),
        root
    );
    assert_eq!(
        resolve(None, None, Some("relative".into()), home, false).unwrap(),
        root.join(".local/state/oh-my-sage")
    );
    assert_eq!(
        resolve(None, Some(root.clone()), None, home, true).unwrap(),
        root.join("oh-my-sage")
    );
    assert_eq!(
        resolve(None, None, None, home, true).unwrap(),
        root.join("AppData/Local/oh-my-sage")
    );
}

#[tokio::test]
async fn journal_only_disappears_after_the_last_hub_is_settled() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let store = FileState::new(root.clone());
    let file = root.join("pending/pending-writes.json");
    let one = "00000000-0000-4000-8000-000000000002";
    let two = "00000000-0000-4000-8000-000000000003";
    let mut fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/hub/pending.json")).unwrap();
    fixture[two] = fixture[one].clone();
    fixture[two]["operation"] = json!(two);
    fixture[two]["hub"][0] = json!(8);
    store
        .update(
            Document::Pending,
            Box::new(move |doc| {
                *doc = fixture;
                Ok(Value::Null)
            }),
        )
        .await
        .unwrap();
    let clear = |id: &'static str| -> mijia_service::ports::Update {
        Box::new(move |doc| {
            assert!(doc.as_object_mut().unwrap().shift_remove(id).is_some());
            Ok(Value::Null)
        })
    };
    store.update(Document::Pending, clear(one)).await.unwrap();
    assert!(file.is_file());
    assert_eq!(
        store.read(Document::Pending).await.unwrap()[two]["hub"][0],
        8
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&file)
            .unwrap();
        assert!(store.update(Document::Pending, clear(two)).await.is_err());
        assert_eq!(
            store.read(Document::Pending).await.unwrap()[two]["operation"],
            two
        );
        drop(held);
    }
    store.update(Document::Pending, clear(two)).await.unwrap();
    assert!(!file.exists());
    assert!(root.join("pending/pending-writes.json.lock").is_file());
    assert_eq!(store.read(Document::Pending).await.unwrap(), json!({}));
}

#[tokio::test]
async fn a_store_owner_excludes_other_writers_until_drop() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let left = FileState::new(root.clone());
    let right = FileState::new(root);
    let guard = left.claim_writer().await.unwrap();
    assert!(matches!(right.claim_writer().await, Err(Error::Busy(_))));
    assert!(right.read(Document::Pending).await.is_ok());
    drop(guard);
    assert!(right.claim_writer().await.is_ok());
}

#[tokio::test]
async fn independent_writers_reload_and_never_revive_discarded_drafts() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let clock = Arc::new(Time::default());
    let left = store(&root, &clock);
    let right = store(&root, &clock);
    let id = left.begin("Synthetic".into(), false, vec![]).await.unwrap();
    let (a, b) = tokio::join!(
        left.append(id, vec![item("a")]),
        right.append(id, vec![item("b")])
    );
    assert_eq!(a.unwrap()["appended"], 1);
    assert_eq!(b.unwrap()["appended"], 1);
    assert_eq!(left.status(id).await.unwrap()["nodeCount"], 2);
    let retry =
        json!({"outputs":{"output":[]},"id":"a","props":{},"inputs":{},"type":"onLoad","cfg":{}});
    assert_eq!(right.append(id, vec![retry]).await.unwrap()["appended"], 0);
    let mut conflict = item("a");
    conflict["props"]["extra"] = json!(1);
    assert!(left.append(id, vec![item("c"), conflict]).await.is_err());
    assert!(
        left.edit(id, vec![item("a"), item("a")], vec![])
            .await
            .is_err()
    );
    assert_eq!(right.status(id).await.unwrap()["nodeCount"], 2);
    let Reservation::Active(owner) = left.reserve(id).await.unwrap() else {
        panic!()
    };
    assert!(matches!(right.reserve(id).await, Err(Error::Busy(_))));
    assert!(right.discard(id).await.unwrap());
    assert!(!left.finish(*owner, true).await.unwrap());
    assert!(left.append(id, vec![item("c")]).await.is_err());
    assert!(right.status(id).await.is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(root.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(
            root.join("graph-drafts.json")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[tokio::test]
async fn interruption_reuses_the_reserved_id_and_failure_is_atomic() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let clock = Arc::new(Time::default());
    let drafts = store(&root, &clock);
    let id = drafts.begin("Demo".into(), true, vec![]).await.unwrap();
    drafts.append(id, vec![item("a")]).await.unwrap();
    let Reservation::Active(first) = drafts.reserve(id).await.unwrap() else {
        panic!()
    };
    let graph_id = first.graph_id().clone();
    drop(first);
    let fresh = store(&root, &clock);
    let Reservation::Active(next) = fresh.reserve(id).await.unwrap() else {
        panic!()
    };
    assert!(next.recovering);
    assert_eq!(next.graph_id(), &graph_id);
    assert!(fresh.finish(*next, true).await.unwrap());
    assert!(
        matches!(drafts.reserve(id).await.unwrap(),Reservation::Saved(saved) if saved == graph_id)
    );
    let file = root.join("graph-drafts.json");
    let before = fs::read(&file).unwrap();
    let state = FileState::new(root.clone());
    let result = state
        .update(
            Document::Drafts,
            Box::new(|doc| {
                *doc = json!({});
                Err(Error::Storage("interrupted"))
            }),
        )
        .await;
    assert!(result.is_err());
    assert_eq!(fs::read(&file).unwrap(), before);
    fs::write(&file, b"{").unwrap();
    assert!(drafts.begin("Example".into(), true, vec![]).await.is_err());
    assert_eq!(fs::read(&file).unwrap(), b"{");
}

#[cfg(windows)]
#[tokio::test]
async fn windows_sharing_violation_preserves_the_previous_draft() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let drafts = store(&root, &Arc::new(Time::default()));
    let id = drafts
        .begin("Original".into(), false, vec![])
        .await
        .unwrap();
    drafts.append(id, vec![item("a")]).await.unwrap();
    let path = root.join("graph-drafts.json");
    let before = fs::read(&path).unwrap();
    // 读写共享但不授予 FILE_SHARE_DELETE，确保读旧文档成功，只在替换时失败。
    let reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&path)
        .unwrap();
    assert!(matches!(
        drafts.append(id, vec![item("b")]).await,
        Err(Error::Storage("cannot replace document"))
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    assert_eq!(drafts.status(id).await.unwrap()["nodeIds"], json!(["a"]));
    drop(reader);
    drafts.append(id, vec![item("b")]).await.unwrap();
    assert_eq!(
        drafts.status(id).await.unwrap()["nodeIds"],
        json!(["a", "b"])
    );
}

#[cfg(unix)]
#[tokio::test]
async fn private_documents_and_locks_reject_links_or_shared_files() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let drafts = store(&root, &Arc::new(Time::default()));
    let id = drafts
        .begin("Original".into(), false, vec![])
        .await
        .unwrap();
    let file = FileState::new(root.clone());
    let writer = file.claim_writer().await.unwrap();
    let owner = file.claim(id).await.unwrap();
    for entry in [
        root.join("graph-drafts.json"),
        root.join("graph-drafts.json.lock"),
        root.join("writer.lock"),
        root.join(format!("draft-{id}.lock")),
    ] {
        assert_eq!(
            entry.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    drop((owner, writer));
    let path = root.join("graph-drafts.json");
    let before = fs::read(&path).unwrap();
    // 此文件是本用例在独立临时目录创建的合成数据，父目录仍为 0700。
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(matches!(
        file.read(Document::Drafts).await,
        Err(Error::Storage(_))
    ));
    assert!(matches!(
        drafts.append(id, vec![item("b")]).await,
        Err(Error::Storage(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    let target = root.join("other.json");
    fs::rename(&path, &target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, &path).unwrap();
    assert!(matches!(
        drafts.append(id, vec![item("b")]).await,
        Err(Error::Storage(_))
    ));
    assert!(path.is_symlink());
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[tokio::test]
async fn legacy_drafts_and_limits() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let clock = Arc::new(Time::default());
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/hub/scenarios.json")).unwrap();
    let old = fixture["restored"].clone();
    let id = old
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    FileState::new(root.clone())
        .update(
            Document::Drafts,
            Box::new(move |doc| {
                *doc = old;
                Ok(Value::Null)
            }),
        )
        .await
        .unwrap();
    let drafts = store(&root, &clock);
    let Reservation::Active(first) = drafts.reserve(id).await.unwrap() else {
        panic!()
    };
    assert!(first.recovering);
    assert_eq!(first.graph_id().as_str(), "1000000000001");
    drop(first);
    clock.0.store(TTL_MS + 2, Ordering::SeqCst);
    assert!(drafts.status(id).await.is_err());
    let id = drafts.begin("Bounds".into(), true, vec![]).await.unwrap();
    let mut huge = item("x");
    huge["props"]["v"] = json!("x".repeat(128 * 1024));
    assert!(drafts.append(id, vec![huge]).await.is_err());
    assert!(drafts.append(id, vec![item("x"); 26]).await.is_err());
    for group in 0..20 {
        let nodes = (0..25)
            .map(|index| item(&format!("n{}", 25 * group + index)))
            .collect();
        drafts.append(id, nodes).await.unwrap();
    }
    assert!(drafts.append(id, vec![item("extra")]).await.is_err());
    assert_eq!(drafts.status(id).await.unwrap()["nodeCount"], 500);
    let mut oversized = item("n0");
    oversized["props"]["v"] = json!("x".repeat(2 * 1024 * 1024));
    assert!(drafts.edit(id, vec![oversized], vec![]).await.is_err());
    for _ in 1..20 {
        drafts.begin("Another".into(), true, vec![]).await.unwrap();
    }
    assert!(
        drafts
            .begin("Over limit".into(), true, vec![])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn discarded_owner_lock_survives_until_release_across_processes() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let drafts = store(&root, &Arc::new(Time::default()));
    let id = drafts
        .begin("Synthetic".into(), true, vec![])
        .await
        .unwrap();
    let file = FileState::new(root.clone());
    let owner = file.claim(id).await.unwrap();
    let path = root.join(format!("draft-{id}.lock"));
    run_competitor(&root, id, "discard");
    assert!(
        file.read(Document::Drafts)
            .await
            .unwrap()
            .get(id.to_string())
            .is_none()
    );
    assert!(path.is_file());
    drop(owner);
    file.clone().read(Document::Drafts).await.unwrap();
    assert!(!path.exists());
    assert!(root.join("graph-drafts.json.lock").is_file());
}

#[tokio::test]
async fn startup_sweeps_only_canonical_empty_orphans_after_a_valid_read() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let drafts = store(&root, &Arc::new(Time::default()));
    let id = drafts
        .begin("Synthetic".into(), true, vec![])
        .await
        .unwrap();
    let active = drafts.begin("Retain".into(), true, vec![]).await.unwrap();
    run_competitor(&root, id, "orphan");
    let path = root.join(format!("draft-{id}.lock"));
    assert!(path.is_file());
    let live = root.join(format!("draft-{active}.lock"));
    let nonempty = root.join(format!("draft-{}.lock", Uuid::new_v4()));
    let unknown = root.join("draft-other.lock");
    for preserve in [&live, &nonempty, &unknown] {
        fs::copy(&path, preserve).unwrap();
    }
    fs::write(&nonempty, b"unknown content").unwrap();
    #[cfg(unix)]
    let link = root.join(format!("draft-{}.lock", Uuid::new_v4()));
    #[cfg(unix)]
    std::os::unix::fs::symlink(&unknown, &link).unwrap();
    let doc = root.join("graph-drafts.json");
    let before = fs::read(&doc).unwrap();
    fs::write(&doc, b"{").unwrap();
    let state = FileState::new(root.clone());
    assert!(state.read(Document::Drafts).await.is_err());
    assert!(path.is_file());
    fs::write(&doc, &before).unwrap();
    state.read(Document::Drafts).await.unwrap();
    assert!(!path.exists());
    assert!(live.is_file() && unknown.is_file());
    assert_eq!(fs::read(&nonempty).unwrap(), b"unknown content");
    #[cfg(unix)]
    assert!(link.is_symlink());
    assert_eq!(fs::read(&doc).unwrap(), before);
    // 同一实例只扫描一次，重启时再处理后来出现的遗留文件。
    fs::copy(&live, &path).unwrap();
    state.clone().read(Document::Drafts).await.unwrap();
    assert!(path.is_file());
    FileState::new(root).read(Document::Drafts).await.unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn another_process_cannot_own_the_same_commit() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("private");
    let drafts = store(&root, &Arc::new(Time::default()));
    let id = drafts
        .begin("Exclusive".into(), false, vec![])
        .await
        .unwrap();
    drafts.append(id, vec![item("a")]).await.unwrap();
    let Reservation::Active(owner) = drafts.reserve(id).await.unwrap() else {
        panic!()
    };
    let file = FileState::new(root.clone());
    let writer = file.claim_writer().await.unwrap();
    run_competitor(&root, id, "busy");
    drafts.finish(*owner, false).await.unwrap();
    drop(writer);
    assert_eq!(drafts.status(id).await.unwrap()["status"], "building");

    run_competitor(&root, id, "interrupted");
    let _writer = file.claim_writer().await.unwrap();
    let status = drafts.status(id).await.unwrap();
    assert_eq!(status["nodeIds"], json!(["a", "b"]));
    assert_eq!(status["status"], "committing");
    let Reservation::Active(recovered) = drafts.reserve(id).await.unwrap() else {
        panic!()
    };
    assert!(recovered.recovering);
    assert_eq!(
        recovered.graph_id().as_str(),
        status["graphId"].as_str().unwrap()
    );
    drafts.finish(*recovered, true).await.unwrap();
    assert!(matches!(
        drafts.reserve(id).await.unwrap(),
        Reservation::Saved(_)
    ));
}

fn run_competitor(root: &Path, id: Uuid, phase: &str) {
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "competing_owner", "--ignored"])
        .env("MIJIA_TEST_ROOT", root)
        .env("MIJIA_TEST_ID", id.to_string())
        .env("MIJIA_TEST_PHASE", phase)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{phase}: {}",
        String::from_utf8_lossy(&child.stdout)
    );
    assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
}

#[tokio::test]
#[ignore = "launched only by the two-process ownership case"]
async fn competing_owner() {
    let root = std::env::var_os("MIJIA_TEST_ROOT").unwrap();
    let id = std::env::var("MIJIA_TEST_ID").unwrap().parse().unwrap();
    let root = Path::new(&root);
    let file = FileState::new(root.to_owned());
    match std::env::var("MIJIA_TEST_PHASE").unwrap().as_str() {
        phase @ ("discard" | "orphan") => {
            let owner = if phase == "orphan" {
                Some(file.claim(id).await.unwrap())
            } else {
                None
            };
            let drafts = store(root, &Arc::new(Time::default()));
            assert!(drafts.discard(id).await.unwrap());
            FileState::new(root.to_owned())
                .read(Document::Drafts)
                .await
                .unwrap();
            assert!(root.join(format!("draft-{id}.lock")).is_file());
            if let Some(owner) = owner {
                std::mem::forget(owner);
            }
        }
        "busy" => {
            assert!(matches!(file.claim(id).await, Err(Error::Busy(_))));
            assert!(matches!(file.claim_writer().await, Err(Error::Busy(_))));
        }
        "interrupted" => {
            let writer = file.claim_writer().await.unwrap();
            let drafts = store(root, &Arc::new(Time::default()));
            drafts.append(id, vec![item("b")]).await.unwrap();
            let Reservation::Active(owner) = drafts.reserve(id).await.unwrap() else {
                panic!()
            };
            assert!(!owner.recovering);
            // 故意不执行两个守卫的析构。父进程必须能在本进程退出后重新取得两把锁。
            std::mem::forget((writer, owner));
        }
        _ => panic!("unexpected test phase"),
    }
}
