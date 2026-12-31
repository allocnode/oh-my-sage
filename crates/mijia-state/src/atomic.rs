use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{BufWriter, ErrorKind, Read, Write},
    path::Path,
};

use mijia_service::{Error, Result};
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value, json};
use tempfile::NamedTempFile;

const MAX_STORE: u64 = 64 * 1024 * 1024;

// Windows 的 ACL 继承自用户选择的私有目录。拒绝重解析点，避免通过目录联接转向其它路径。
fn check_access(meta: &fs::Metadata) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(Error::Storage("state directory and files must be private"));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Error::Storage("state path must not be a reparse point"));
        }
    }
    Ok(())
}

pub fn directory(path: &Path) -> Result<()> {
    let mut create = fs::DirBuilder::new();
    create.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        create.mode(0o700);
    }
    create
        .create(path)
        .map_err(|_| Error::Storage("cannot create private directory"))?;
    let meta = path
        .symlink_metadata()
        .map_err(|_| Error::Storage("cannot inspect state directory"))?;
    if !meta.is_dir() {
        return Err(Error::Storage("state directory must be a local directory"));
    }
    check_access(&meta)
}

pub(crate) fn regular_file(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(info) if info.is_file() => check_access(&info).map(|()| true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        _ => Err(Error::Storage("not a regular state file")),
    }
}

// The lock lives on a stable sibling. Never replace or unlink an active lock.
pub fn lock(path: &Path, wait: bool) -> Result<File> {
    regular_file(path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(path)
        .map_err(|_| Error::Storage("cannot open lock file"))?;
    if wait {
        file.lock()
            .map_err(|_| Error::Storage("cannot lock document"))?;
    } else {
        file.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => Error::Busy("draft commit"),
            TryLockError::Error(_) => Error::Storage("cannot lock draft"),
        })?;
    }
    Ok(file)
}

/// 调用方持续持有草稿文档锁，其他进程无法在释放独占锁和删除文件之间取得新租约。
pub(super) fn retire_draft_lock(path: &Path) -> Result<()> {
    if !regular_file(path)? {
        return Ok(());
    }
    let guard = lock(path, false)?;
    if guard.metadata().is_ok_and(|meta| meta.len() == 0) {
        drop(guard);
        fs::remove_file(path).map_err(|_| Error::Storage("cannot retire draft lock"))?;
    }
    Ok(())
}

// 直接反序列化为 Value 时，重复的草稿或操作 ID 会静默覆盖前一条记录。
// 在构造文档时检查原始键，保留记录内部的扩展字段、数值精度和顺序。
struct Records;

impl<'de> Visitor<'de> for Records {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object with unique record IDs")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<Value, M::Error> {
        let mut records = Map::new();
        while let Some((key, record)) = map.next_entry()? {
            if records.insert(key, record).is_some() {
                return Err(serde::de::Error::custom("duplicate record ID"));
            }
        }
        Ok(Value::Object(records))
    }
}

/// Read a private Xiaomi authorization document, without following an account-file symlink.
pub fn read_grant(path: &Path) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    let fail = || Error::Storage("private Xiaomi credentials unavailable");
    let meta = path.symlink_metadata().map_err(|_| fail())?;
    if !meta.is_file() || meta.len() > 8192 {
        return Err(fail());
    }
    check_access(&meta)?;
    let f = File::open(path).map_err(|_| fail())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let file = f.metadata().map_err(|_| fail())?;
        if file.mode() & 0o077 != 0 || file.dev() != meta.dev() || file.ino() != meta.ino() {
            return Err(fail());
        }
    }
    let mut data = zeroize::Zeroizing::new(Vec::with_capacity(8193));
    f.take(8193).read_to_end(&mut data).map_err(|_| fail())?;
    if data.is_empty() || data.len() > 8192 {
        return Err(fail());
    }
    Ok(data)
}

pub fn load(path: &Path) -> Result<Value> {
    if !regular_file(path)? {
        return Ok(json!({}));
    }
    let file = File::open(path).map_err(|_| Error::Storage("cannot read document"))?;
    let mut bytes = Vec::new();
    file.take(MAX_STORE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Storage("incomplete read"))?;
    if bytes.len() as u64 > MAX_STORE {
        return Err(Error::Storage("document too large"));
    }
    let mut decoder = serde_json::Deserializer::from_slice(
        bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes),
    );
    let value = decoder
        .deserialize_map(Records)
        .map_err(|_| Error::Storage("invalid state document"))?;
    decoder
        .end()
        .map_err(|_| Error::Storage("invalid state JSON"))?;
    Ok(value)
}

fn stage(parent: &Path, value: &Value) -> Result<NamedTempFile> {
    if !value.is_object() {
        return Err(Error::Storage("invalid replacement"));
    }
    let mut temp = NamedTempFile::new_in(parent)
        .map_err(|_| Error::Storage("cannot create temporary file"))?;
    // 数组元素和 JSON 标点会触发大量短写，先合并，仍在替换之前完整同步。
    {
        let mut writer = BufWriter::with_capacity(64 * 1024, &mut temp);
        serde_json::to_writer(&mut writer, value)
            .map_err(|_| Error::Storage("cannot serialize document"))?;
        writer
            .flush()
            .map_err(|_| Error::Storage("cannot flush document"))?;
    }
    if temp
        .as_file()
        .metadata()
        .map_err(|_| Error::Storage("cannot inspect document"))?
        .len()
        > MAX_STORE
    {
        return Err(Error::Storage("document too large"));
    }
    temp.as_file()
        .sync_all()
        .map_err(|_| Error::Storage("cannot sync document"))?;
    Ok(temp)
}

fn persist(temp: NamedTempFile, path: &Path) -> Result<()> {
    // Windows 上扫描器短暂持有目标文件时，只重试原子替换，不删旧文件。
    #[cfg(windows)]
    let mut temp = temp;
    #[cfg(windows)]
    for delay in [10, 25, 50, 100] {
        match temp.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) if matches!(error.error.raw_os_error(), Some(5 | 32 | 33)) => {
                temp = error.file;
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            Err(_) => return Err(Error::Storage("cannot replace document")),
        }
    }
    temp.persist(path)
        .map_err(|_| Error::Storage("cannot replace document"))?;
    Ok(())
}

pub fn replace(path: &Path, value: &Value) -> Result<()> {
    let parent = path
        .parent()
        .ok_or(Error::Storage("missing state directory"))?;
    persist(stage(parent, value)?, path)?;
    sync_parent(parent)
}

/// Only called with the stable document lock held after an exact update
/// removed the final entry. A missing journal and an empty object are identical.
pub(super) fn remove_empty_journal(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .ok_or(Error::Storage("missing state directory"))?;
    if regular_file(path)? {
        fs::remove_file(path).map_err(|_| Error::Storage("cannot remove empty journal"))?;
        sync_parent(parent)?;
    }
    Ok(())
}

fn sync_parent(_parent: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(_parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| Error::Storage("document replaced but directory sync failed"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_record_ids_and_trailing_input_are_not_silently_discarded() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.json");
        replace(&path, &json!({})).unwrap();
        for invalid in [
            r#"{"id":1,"id":2}"#,
            r#"{"id":1,"i\u0064":2}"#,
            r#"{"id":1} {}"#,
            r#"[]"#,
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(matches!(load(&path), Err(Error::Storage(_))));
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
        fs::write(
            &path,
            "\u{feff}{\"id\":{\"vendor\":12345678901234567890123456789}}\n",
        )
        .unwrap();
        assert_eq!(
            load(&path).unwrap()["id"]["vendor"].to_string(),
            "12345678901234567890123456789"
        );
    }

    #[test]
    fn interruption_after_sync_preserves_old_document() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("private");
        directory(&parent).unwrap();
        let path = parent.join("drafts.json");
        replace(&path, &json!({"revision":1})).unwrap();
        let before = fs::read(&path).unwrap();
        let next = json!({"revision":2});
        let pending = stage(&parent, &next).unwrap();
        assert_eq!(pending.path().parent(), Some(parent.as_path()));
        assert_eq!(load(pending.path()).unwrap(), next);
        assert_eq!(fs::read(&path).unwrap(), before);
        // 模拟同步完成、重命名前中止。Unix 上同时验证重命名源消失的错误路径。
        #[cfg(unix)]
        {
            fs::remove_file(pending.path()).unwrap();
            assert!(matches!(persist(pending, &path), Err(Error::Storage(_))));
        }
        #[cfg(not(unix))]
        drop(pending);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
        replace(&path, &next).unwrap();
        assert_eq!(load(&path).unwrap(), next);
    }
}
