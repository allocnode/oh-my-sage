//! Best-effort disk tier below Inventory's per-URN OnceCell. Public metadata
//! only. Missing, stale, oversized and unsafe files all fall through to HTTPS.
use super::{MAX_DEFINITION, Value, definition_url};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{
    fs::{self, File, Metadata},
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

const TTL: u64 = 7 * 24 * 60 * 60;

const MAX_ENTRIES: usize = 512;
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILE: u64 = MAX_DEFINITION as u64 + 1024;
const FOLDER: &str = "miot-models-v2";
static WRITER: Mutex<()> = Mutex::new(());

pub(super) fn versioned(urn: &str) -> bool {
    let Some(rest) = urn.strip_prefix("urn:miot-spec-v2:device:") else {
        return false;
    };
    let mut parts = rest.split(':');
    (0..3).all(|_| parts.next().is_some_and(|s| !s.is_empty()))
        && parts
            .next()
            .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        && parts.all(|part| !part.is_empty())
}

fn filename(urn: &str) -> String {
    format!("{:x}.json", Sha256::digest(urn.as_bytes()))
}

fn private(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || (meta.is_file() && meta.nlink() != 1) {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        } // also reject junctions
    }
    true
}

fn folder(root: &Path, create: bool) -> Option<PathBuf> {
    if !root.is_absolute() || root.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let dir = root.join(FOLDER);
    for p in [root, dir.as_path()] {
        if create {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(false); // never invent a missing parent directory
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            if let Err(error) = builder.create(p)
                && error.kind() != ErrorKind::AlreadyExists
            {
                return None;
            }
        }
        let meta = p.symlink_metadata().ok()?;
        if !meta.is_dir() || !private(&meta) {
            return None;
        }
    }
    Some(dir)
}

fn public(value: &Value) -> bool {
    match value {
        Value::Array(a) => a.iter().all(public),
        Value::Object(o) => o.iter().all(|(key, v)| {
            !matches!(
                key.to_ascii_lowercase().as_str(),
                "did"
                    | "device_id"
                    | "deviceid"
                    | "hub_did"
                    | "hubdid"
                    | "device-id"
                    | "servicetoken"
                    | "passtoken"
                    | "pass_token"
                    | "user_id"
                    | "userid"
                    | "token"
                    | "access_token"
                    | "password"
                    | "authorization"
                    | "mac"
                    | "localip"
            ) && public(v)
        }),
        _ => true,
    }
}

fn valid(urn: &str, model: &Value) -> bool {
    versioned(urn)
        && definition_url(urn).is_ok()
        && model["type"] == urn
        && public(model)
        && mijia_service::inventory::normalize(model).is_ok()
}

fn now() -> Option<u64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
}

fn digest(saved: u64, bytes: &[u8]) -> String {
    let hash = Sha256::new()
        .chain_update(saved.to_be_bytes())
        .chain_update(bytes);
    format!("{:x}", hash.finalize())
}

pub(super) fn load(root: &Path, urn: &str) -> Option<Value> {
    let path = folder(root, false)?.join(filename(urn));
    let (saved, value) = read_verified(&path, urn)?;
    (now()?.checked_sub(saved)? < TTL).then_some(value)
}

fn read_verified(path: &Path, urn: &str) -> Option<(u64, Value)> {
    let meta = path.symlink_metadata().ok()?;
    if !private(&meta) || !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let file = File::open(path).ok()?;
    let opened = file.metadata().ok()?;
    if !private(&opened) || !opened.is_file() || opened.len() != meta.len() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != meta.dev() || opened.ino() != meta.ino() {
            return None;
        }
    }
    let mut raw = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_FILE + 1).read_to_end(&mut raw).ok()?;
    if raw.len() as u64 != meta.len() {
        return None;
    }
    let mut doc: Value = serde_json::from_slice(&raw).ok()?;
    if doc.as_object()?.len() != 3 {
        return None;
    }
    let saved = doc["saved"].as_u64()?;
    let model = doc.get_mut("model")?.take();
    let bytes = serde_json::to_vec(&model).ok()?;
    if bytes.len() > MAX_DEFINITION || doc["sha256"] != digest(saved, &bytes) || !valid(urn, &model)
    {
        return None;
    }
    Some((saved, model))
}

fn room(dir: &Path, path: &Path, additional: u64) -> Option<()> {
    let mut bytes = additional;
    let mut count = 1;
    for item in fs::read_dir(dir).ok()?.take(MAX_ENTRIES + 1) {
        let item = item.ok()?;
        if item.path() != path {
            let meta = item.path().symlink_metadata().ok()?;
            if !private(&meta) || !meta.is_file() {
                return None;
            }
            bytes = bytes.checked_add(meta.len())?;
            count += 1;
            if count > MAX_ENTRIES || bytes > MAX_BYTES {
                return None;
            }
        }
    }
    Some(())
}

pub(super) fn save(root: &Path, urn: &str, model: &Value) -> Option<()> {
    publish(root, urn, model, now()?)
}

fn publish(root: &Path, urn: &str, model: &Value, saved: u64) -> Option<()> {
    if !valid(urn, model) {
        return None;
    }
    let bytes = serde_json::to_vec(model).ok()?;
    if bytes.len() > MAX_DEFINITION {
        return None;
    }
    let sha = digest(saved, &bytes);
    let head = format!(r#"{{"saved":{saved},"sha256":"{sha}","model":"#);
    let _guard = WRITER.lock().ok()?;
    let dir = folder(root, true)?;
    let path = dir.join(filename(urn));
    room(&dir, &path, (head.len() + bytes.len() + 1) as u64)?;
    let replace = match path.symlink_metadata() {
        Ok(_) => {
            // Only replace a verified, expired entry for this exact URN.
            let (old, _) = read_verified(&path, urn)?;
            // Another caller may have observed a later second before it won the lock.
            if saved.saturating_sub(old) < TTL {
                return Some(());
            }
            true
        }
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        _ => return None,
    };
    let mut entropy = [0u8; 16];
    OsRng.try_fill_bytes(&mut entropy).ok()?;
    let temp = dir.join(format!(".{:032x}.tmp", u128::from_le_bytes(entropy)));
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).ok()?;
    // These entries are reconstructible. Close before publishing and detect
    // interrupted writes via the digest rather than flushing a recovery log.
    let write = file
        .write_all(head.as_bytes())
        .and_then(|()| file.write_all(&bytes))
        .and_then(|()| file.write_all(b"}"));
    drop(file);
    let result = write.and_then(|()| {
        if replace {
            fs::rename(&temp, &path)
        } else {
            // Publish a new entry only if its key is still unoccupied.
            fs::hard_link(&temp, &path)
        }
    });
    if !replace || result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.ok()
}

#[cfg(test)]
mod tests;
