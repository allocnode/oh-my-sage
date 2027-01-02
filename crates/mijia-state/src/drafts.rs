mod calibration;

use std::{
    collections::HashSet,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use mijia_service::{
    Error, Result,
    ports::{Document, Operation, Owner, State, Update},
};
use serde_json::Value;
use uuid::Uuid;

use crate::atomic;

const PREFERENCES: &str = "device-preferences.json";

#[derive(Clone)]
pub struct FileState {
    root: PathBuf,
    cleanup: Arc<Cleanup>,
    archive: Option<Arc<dyn mijia_service::samples::Archive>>,
}

struct Reservation {
    file: File,
    draft: Option<(Uuid, Arc<Cleanup>)>,
}
impl Owner for Reservation {}

impl Drop for Reservation {
    fn drop(&mut self) {
        // A fork or a duplicated descriptor may outlive the logical owner.
        // Release its lock now, even when another descriptor is still open.
        let _ = self.file.unlock();
        // 另一进程可能在提交期间丢弃草稿。析构时只登记 ID，磁盘操作留在阻塞线程。
        if let Some((id, cleanup)) = &self.draft {
            cleanup.defer(*id);
        }
    }
}

#[derive(Default)]
struct Cleanup {
    scan: OnceLock<()>,
    retry: Mutex<HashSet<Uuid>>,
}

impl Cleanup {
    fn defer(&self, id: Uuid) {
        if let Ok(mut retry) = self.retry.lock() {
            retry.insert(id);
        }
    }

    // 仅在成功读取草稿文档且持有 graph-drafts.json.lock 时调用。
    fn collect(&self, root: &Path, current: &Value) {
        let mut ids = match self.retry.lock() {
            Ok(mut retry) => std::mem::take(&mut *retry),
            Err(_) => return,
        };
        // 启动后的第一次访问清理上次崩溃遗留的孤儿。克隆共享标记，后续只处理已知 ID。
        self.scan.get_or_init(|| {
            let Ok(entries) = fs::read_dir(root) else {
                return;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if let Some(raw) = name
                    .to_str()
                    .and_then(|s| s.strip_prefix("draft-"))
                    .and_then(|s| s.strip_suffix(".lock"))
                    && let Ok(id) = Uuid::parse_str(raw)
                    && id.to_string() == raw
                {
                    ids.insert(id);
                }
            }
        });
        self.retire(root, current, ids);
    }

    fn retire(&self, root: &Path, current: &Value, ids: impl IntoIterator<Item = Uuid>) {
        for id in ids {
            if current.get(id.to_string()).is_some() {
                continue;
            }
            let path = root.join(format!("draft-{id}.lock"));
            if matches!(atomic::retire_draft_lock(&path), Err(Error::Busy(_))) {
                self.defer(id);
            }
        }
    }
}

fn blocking<T: Send + 'static>(
    op: impl FnOnce() -> Result<T> + Send + 'static,
) -> Operation<'static, T> {
    Box::pin(async move {
        tokio::task::spawn_blocking(op)
            .await
            .map_err(|_| Error::Storage("state worker stopped"))?
    })
}

impl FileState {
    pub fn with_retention(root: PathBuf, (days, rows): (u32, u32)) -> Self {
        Self {
            archive: crate::archive::scoped(root.clone(), days, rows),
            root,
            cleanup: Arc::default(),
        }
    }

    pub fn new(root: PathBuf) -> Self {
        Self {
            archive: crate::archive::configured(root.clone()),
            root,
            cleanup: Arc::default(),
        }
    }

    fn access(&self, document: Document, edit: Option<Update>) -> Operation<'static, Value> {
        let root = self.root.clone();
        let cleanup = self.cleanup.clone();
        blocking(move || {
            // 未启用个性化时，普通查询不创建目录、空配置或锁。文件存在后和写入共用文档锁。
            if document == Document::Preferences
                && edit.is_none()
                && root
                    .join(PREFERENCES)
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                return Ok(serde_json::json!({}));
            }
            atomic::directory(&root)?;
            let (root, filename) = match document {
                Document::Drafts => (root, "graph-drafts.json"),
                Document::Pending => (crate::pending::directory(&root)?, "pending-writes.json"),
                Document::Preferences => (root, PREFERENCES),
                Document::Automation => (root, "automation-state.json"),
                Document::LocalRoster => (root, "native-roster.json"),
            };
            let _guard = atomic::lock(&root.join(format!("{filename}.lock")), true)?;
            let path = root.join(filename);
            let mut current = atomic::load(&path)?;
            if document == Document::Pending {
                crate::pending::validate(&current)?;
            } else if document == Document::Drafts {
                cleanup.collect(&root, &current);
            }
            let Some(edit) = edit else {
                return Ok(current);
            };
            let had_pending = document == Document::Pending
                && current
                    .as_object()
                    .is_some_and(|records| !records.is_empty());
            let previous: Vec<Uuid> = if document == Document::Drafts {
                current
                    .as_object()
                    .into_iter()
                    .flat_map(|map| map.keys())
                    .filter_map(|key| Uuid::parse_str(key).ok())
                    .collect()
            } else {
                vec![]
            };
            let reply = edit(&mut current)?;
            if document == Document::Pending {
                crate::pending::validate(&current)?;
                if had_pending
                    && current
                        .as_object()
                        .is_some_and(|records| records.is_empty())
                {
                    // Keep the sibling lock. Never unlink a nonempty or malformed journal.
                    atomic::remove_empty_journal(&path)?;
                    return Ok(reply);
                }
            }
            atomic::replace(&path, &current)?;
            cleanup.retire(&root, &current, previous);
            Ok(reply)
        })
    }
}

impl State for FileState {
    fn archive(&self) -> Option<Arc<dyn mijia_service::samples::Archive>> {
        self.archive.clone()
    }

    fn claim_writer(&self) -> Operation<'_, Box<dyn Owner>> {
        let root = self.root.clone();
        blocking(move || {
            atomic::directory(&root)?;
            let file =
                atomic::lock(&root.join("writer.lock"), false).map_err(|error| match error {
                    Error::Busy(_) => Error::Busy("another writer owns the state directory"),
                    other => other,
                })?;
            Ok(Box::new(Reservation { file, draft: None }) as Box<dyn Owner>)
        })
    }

    fn read(&self, document: Document) -> Operation<'_, Value> {
        self.access(document, None)
    }

    fn update(&self, document: Document, edit: Update) -> Operation<'_, Value> {
        self.access(document, Some(edit))
    }

    fn claim(&self, draft: Uuid) -> Operation<'_, Box<dyn Owner>> {
        let root = self.root.clone();
        let cleanup = self.cleanup.clone();
        blocking(move || {
            atomic::directory(&root)?;
            let _guard = atomic::lock(&root.join("graph-drafts.json.lock"), true)?;
            let current = atomic::load(&root.join("graph-drafts.json"))?;
            cleanup.collect(&root, &current);
            if current.get(draft.to_string()).is_none() {
                return Err(Error::Unavailable("draft missing or expired"));
            }
            let file = atomic::lock(&root.join(format!("draft-{draft}.lock")), false)?;
            Ok(Box::new(Reservation {
                file,
                draft: Some((draft, cleanup)),
            }) as Box<dyn Owner>)
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn dropping_a_reservation_releases_even_with_an_inherited_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("writer.lock");
        let file = atomic::lock(&path, false).unwrap();
        let inherited = file.try_clone().unwrap();
        let owner = Reservation { file, draft: None };
        assert!(matches!(atomic::lock(&path, false), Err(Error::Busy(_))));
        drop(owner);
        let next = atomic::lock(&path, false).expect("previous owner released its lease");
        drop(inherited);
        assert!(matches!(atomic::lock(&path, false), Err(Error::Busy(_))));
        drop(next);
    }
}
